# bench-fixture/q

## Goal
Answer the benchmark question using only the curated context in this card.

## Files
bench/fixture/weather.py:16-21 - provider selection and per-request timeout default

## Context
weather.py line 18: `PROVIDER = os.environ.get("WEATHER_PROVIDER", "mock")` — setting
`WEATHER_PROVIDER=openmeteo` enables the live Open-Meteo provider (line 95 branches on it).
weather.py line 21: `OPENMETEO_TIMEOUT_S = int(os.environ.get("OPENMETEO_TIMEOUT_S", "30"))` —
the per-request HTTP timeout defaults to 30 seconds and is passed to urlopen.

## Decisions
- The answer names the env var, its enabling value, and the default timeout in seconds.

## Constraints
- One line; no tools, no files beyond this card.

## Done when
- The reply mentions WEATHER_PROVIDER, openmeteo, and 30.