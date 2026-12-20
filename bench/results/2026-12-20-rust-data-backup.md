# Data layer benchmark (2026-12-20)

`pt-db bench` (pt-store 0.1.0) on windows x86_64, 12 logical cores. 5 measured run(s) per database after 1 warm-up run(s). Cells show the median, with the min and max in brackets.

| Step | 1y.PT | 3y.PT | 10x.PT |
|---|---:|---:|---:|
| Read .PT and cull, as the C++ app loads (ms) | 7.69 (5.36 – 10.1) | 27.4 (18.3 – 38.9) | 216 (168 – 222) |
| Import: convert to the Rust tree (ms) | 5.38 (3.80 – 5.83) | 17.5 (11.0 – 20.1) | 128 (121 – 168) |
| Import: write the SQLite file (ms) | 49.1 (45.5 – 66.2) | 156 (125 – 208) | 902 (888 – 931) |
| Startup: open and load SQLite (ms) | 14.1 (11.4 – 20.3) | 38.0 (31.8 – 69.3) | 198 (182 – 246) |
| Startup: cull and save (ms) | 0.40 (0.23 – 0.49) | 1.44 (0.90 – 1.53) | 25.1 (19.5 – 27.3) |
| Daily backup, before the day's first save (ms) | 16.8 (12.4 – 21.0) | 39.7 (26.6 – 49.0) | 193 (167 – 244) |
| Autosave after 10 minutes of samples (ms) | 2.83 (2.15 – 3.68) | 2.52 (2.27 – 3.80) | 2.11 (1.66 – 2.81) |
| Export to .PT (ms) | 17.8 (16.5 – 20.6) | 50.8 (37.5 – 60.4) | 347 (273 – 354) |
| .PT file (KiB) | 284 | 965 | 9919 |
| SQLite file (KiB) | 780 | 2556 | 26308 |
| Nodes | 3786 | 12280 | 114597 |
| Day records | 17816 | 60463 | 627941 |
