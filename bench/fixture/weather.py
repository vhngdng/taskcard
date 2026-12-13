#!/usr/bin/env python3
"""weather-cli: print a one-line current-weather summary.

Sample project invented as neutral benchmark fixture data.
Stdlib only; the Open-Meteo API is public and needs no key.
"""

import argparse
import json
import os
import sys
import time
import urllib.parse
import urllib.request

# Setting WEATHER_PROVIDER=openmeteo enables the live
# Open-Meteo provider; the default keeps the offline mock.
PROVIDER = os.environ.get("WEATHER_PROVIDER", "mock")

# Per-request HTTP timeout for Open-Meteo, in seconds.
OPENMETEO_TIMEOUT_S = int(os.environ.get("OPENMETEO_TIMEOUT_S", "30"))

OPENMETEO_BASE = "https://api.open-meteo.com/v1/forecast"
CACHE_TTL_S = 600
RETRIES = 2

CITIES = {
    "hanoi": (21.03, 105.85),
    "london": (51.51, -0.13),
    "new-york": (40.71, -74.01),
    "sydney": (-33.87, 151.21),
    "tokyo": (35.68, 139.69),
}

MOCK_READINGS = {
    "hanoi": (28.4, 9.0, "humid"),
    "london": (14.1, 18.5, "drizzle"),
    "new-york": (21.7, 12.0, "clear"),
    "sydney": (19.3, 22.0, "windy"),
    "tokyo": (17.8, 7.5, "cloudy"),
}

_cache = {}  # city -> (expires_at, summary_line)


def geocode(city):
    """Return (lat, lon) for a known city, or None."""
    return CITIES.get(city.lower())


def fetch_mock(city):
    temp_c, wind_kph, condition = MOCK_READINGS[city]
    return {"temperature_c": temp_c, "wind_kph": wind_kph,
            "condition": condition}


def fetch_openmeteo(lat, lon):
    params = urllib.parse.urlencode({
        "latitude": lat,
        "longitude": lon,
        "current_weather": "true",
    })
    url = f"{OPENMETEO_BASE}?{params}"
    last_err = None
    for attempt in range(RETRIES + 1):
        try:
            # nosemgrep: dynamic-urllib-use-detected -- fixed https base URL, only query params vary
            with urllib.request.urlopen(url, timeout=OPENMETEO_TIMEOUT_S) as resp:
                payload = json.load(resp)
            current = payload["current_weather"]
            return {
                "temperature_c": float(current["temperature"]),
                "wind_kph": float(current["windspeed"]),
                "condition": f"wmo-{current['weathercode']}",
            }
        except (OSError, ValueError, KeyError) as err:
            last_err = err
            time.sleep(0.5 * (attempt + 1))
    raise RuntimeError(f"open-meteo failed after retries: {last_err}")


def summarize(city, reading):
    return (f"{city}: {reading['temperature_c']:.1f}C, "
            f"wind {reading['wind_kph']:.1f} km/h, "
            f"{reading['condition']}")


def weather(city):
    now = time.monotonic()
    hit = _cache.get(city)
    if hit and hit[0] > now:
        return hit[1]
    coords = geocode(city)
    if coords is None:
        raise KeyError(f"unknown city: {city}")
    if PROVIDER == "openmeteo":
        try:
            reading = fetch_openmeteo(*coords)
        except RuntimeError as err:
            print(f"warning: {err}; using mock", file=sys.stderr)
            reading = fetch_mock(city)
    else:
        reading = fetch_mock(city)
    line = summarize(city, reading)
    _cache[city] = (now + CACHE_TTL_S, line)
    return line


def main(argv=None):
    parser = argparse.ArgumentParser(description="One-line current weather.")
    parser.add_argument("city", help="city name, e.g. hanoi")
    args = parser.parse_args(argv)
    try:
        print(weather(args.city.lower()))
    except KeyError as err:
        print(str(err), file=sys.stderr)
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())