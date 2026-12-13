# weather-cli spec (sample fixture)

A made-up project used as neutral data for the taskcard benchmarks. Nothing here is a real
product; the Open-Meteo API is public and needs no key.

## Goal

`weather <city>` prints exactly one line: `hanoi: 28.4C, wind 9.0 km/h, humid`.

## Providers

- `mock` (default): offline readings from a built-in table; no network.
- `openmeteo`: live Open-Meteo API. Enabled by setting the env var
  `WEATHER_PROVIDER=openmeteo`.

## Configuration (env vars)

- `WEATHER_PROVIDER`: `mock` (default) or `openmeteo`.
- `OPENMETEO_TIMEOUT_S`: per-request HTTP timeout in seconds; default **30**.
- Cache TTL is fixed in code at 600 seconds per city.

## Behavior

- Cities are geocoded from a built-in table (hanoi, london, new-york, sydney, tokyo).
- Unknown city: message on stderr, exit code 2.
- Open-Meteo calls retry twice with a short backoff; on final failure the CLI prints a warning
  to stderr and falls back to the mock reading.
- Readings are cached per city for 600 seconds.
- stdout carries exactly one summary line; warnings go to stderr.

## Implementation notes

- Python 3, stdlib only (argparse, json, urllib).
- `fetch_openmeteo` passes `timeout=OPENMETEO_TIMEOUT_S` to urlopen.
- `weather()` checks the cache before any provider call.

## Tests

- `python3 weather.py hanoi` prints the mock line and exits 0.
- `python3 weather.py atlantis` exits 2.
- With `WEATHER_PROVIDER=openmeteo` and the network blocked, the CLI still prints a line
  (mock fallback) and warns on stderr.