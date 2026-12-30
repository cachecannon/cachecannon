# belady-sim report

Controls: 125 pass, 0 fail.

- CONTROL PASS lru-h2t coder 1%: 377305 vs kv-revisit-admission admit-all 377305
- CONTROL PASS lru-h2t coder 2%: 433577 vs kv-revisit-admission admit-all 433577
- CONTROL PASS lru-h2t coder 5%: 519403 vs kv-revisit-admission admit-all 519403
- CONTROL PASS lru-h2t coder unbounded: 624718 vs kv-revisit-admission admit-all 624718
- CONTROL PASS gate-only coder 1%: 323511 hit, 203812 stored vs kv-revisit-admission diag-gated-suppress-all 323511, 203812
- CONTROL PASS gate-only coder 2%: 433577 hit, 511213 stored vs kv-revisit-admission diag-gated-suppress-all 433577, 511213
- CONTROL PASS gate-only coder 5%: 519403 hit, 425387 stored vs kv-revisit-admission diag-gated-suppress-all 519403, 425387
- CONTROL PASS gate-only coder unbounded: 624718 hit, 320072 stored vs kv-revisit-admission diag-gated-suppress-all 624718, 320072
- CONTROL PASS lru-h2t w0628 1%: 24226257 vs kv-revisit-admission admit-all 24226257
- CONTROL PASS lru-h2t w0628 2%: 24379441 vs kv-revisit-admission admit-all 24379441
- CONTROL PASS lru-h2t w0628 5%: 24416603 vs kv-revisit-admission admit-all 24416603
- CONTROL PASS lru-h2t w0628 unbounded: 24435639 vs kv-revisit-admission admit-all 24435639
- CONTROL PASS gate-only w0628 1%: 24234546 hit, 633053 stored vs kv-revisit-admission diag-gated-suppress-all 24234546, 633053
- CONTROL PASS gate-only w0628 2%: 24379441 hit, 495037 stored vs kv-revisit-admission diag-gated-suppress-all 24379441, 495037
- CONTROL PASS gate-only w0628 5%: 24416603 hit, 457875 stored vs kv-revisit-admission diag-gated-suppress-all 24416603, 457875
- CONTROL PASS gate-only w0628 unbounded: 24435639 hit, 438839 stored vs kv-revisit-admission diag-gated-suppress-all 24435639, 438839
- CONTROL PASS lru-h2t thinking 1%: 70611 vs kv-revisit-admission admit-all 70611
- CONTROL PASS lru-h2t thinking 2%: 76780 vs kv-revisit-admission admit-all 76780
- CONTROL PASS lru-h2t thinking 5%: 82760 vs kv-revisit-admission admit-all 82760
- CONTROL PASS lru-h2t thinking unbounded: 88966 vs kv-revisit-admission admit-all 88966
- CONTROL PASS gate-only thinking 1%: 66134 hit, 70692 stored vs kv-revisit-admission diag-gated-suppress-all 66134, 70692
- CONTROL PASS gate-only thinking 2%: 76118 hit, 109598 stored vs kv-revisit-admission diag-gated-suppress-all 76118, 109598
- CONTROL PASS gate-only thinking 5%: 82760 hit, 113208 stored vs kv-revisit-admission diag-gated-suppress-all 82760, 113208
- CONTROL PASS gate-only thinking unbounded: 88966 hit, 107002 stored vs kv-revisit-admission diag-gated-suppress-all 88966, 107002
- CONTROL PASS lru-h2t traceA 1%: 51524 vs kv-revisit-admission admit-all 51524
- CONTROL PASS lru-h2t traceA 2%: 82054 vs kv-revisit-admission admit-all 82054
- CONTROL PASS lru-h2t traceA 5%: 143136 vs kv-revisit-admission admit-all 143136
- CONTROL PASS lru-h2t traceA unbounded: 207774 vs kv-revisit-admission admit-all 207774
- CONTROL PASS gate-only traceA 1%: 63888 hit, 111428 stored vs kv-revisit-admission diag-gated-suppress-all 63888, 111428
- CONTROL PASS gate-only traceA 2%: 87852 hit, 223445 stored vs kv-revisit-admission diag-gated-suppress-all 87852, 223445
- CONTROL PASS gate-only traceA 5%: 143136 hit, 227708 stored vs kv-revisit-admission diag-gated-suppress-all 143136, 227708
- CONTROL PASS gate-only traceA unbounded: 207774 hit, 163070 stored vs kv-revisit-admission diag-gated-suppress-all 207774, 163070
- CONTROL PASS lru-h2t traceB 1%: 244463 vs kv-revisit-admission admit-all 244463
- CONTROL PASS lru-h2t traceB 2%: 257186 vs kv-revisit-admission admit-all 257186
- CONTROL PASS lru-h2t traceB 5%: 267903 vs kv-revisit-admission admit-all 267903
- CONTROL PASS lru-h2t traceB unbounded: 278150 vs kv-revisit-admission admit-all 278150
- CONTROL PASS gate-only traceB 1%: 240069 hit, 178003 stored vs kv-revisit-admission diag-gated-suppress-all 240069, 178003
- CONTROL PASS gate-only traceB 2%: 257186 hit, 271954 stored vs kv-revisit-admission diag-gated-suppress-all 257186, 271954
- CONTROL PASS gate-only traceB 5%: 267903 hit, 261237 stored vs kv-revisit-admission diag-gated-suppress-all 267903, 261237
- CONTROL PASS gate-only traceB unbounded: 278150 hit, 250990 stored vs kv-revisit-admission diag-gated-suppress-all 278150, 250990
- CONTROL PASS lru-h2t w0607 0.5%: 6.733% vs session-end-del 6.733
- CONTROL PASS lru-h2t w0607 1%: 72.058% vs session-end-del 72.058
- CONTROL PASS lru-h2t w0607 2%: 95.601% vs session-end-del 95.601
- CONTROL PASS lru-h2t w0607 5%: 97.954% vs session-end-del 97.954
- CONTROL PASS lru-h2t w0607 unbounded: 98.065% vs session-end-del 98.065
- CONTROL PASS lru-t2h w0607 1%: 91.582% vs probe 91.582
- CONTROL PASS lru-t2h w0607 2%: 97.186% vs probe 97.186
- CONTROL PASS unbounded traceB: hits {'lru-h2t': 278150, 'lru-t2h': 278150, 's3fifo': 278150, 'gate-only': 278150, 'belady': 278150}
- CONTROL PASS belady >= every arm traceB 1024: 271957 vs {'lru-h2t': 216602, 'lru-t2h': 216740, 's3fifo': 259230, 'gate-only': 208137}
- CONTROL PASS belady prefix-closed after every request traceB 1024: open_requests=0 hits=271957 resident_touches=271957
- CONTROL PASS belady >= every arm traceB 0.5%: 273988 vs {'lru-h2t': 224010, 'lru-t2h': 224151, 's3fifo': 261955, 'gate-only': 215301}
- CONTROL PASS belady prefix-closed after every request traceB 0.5%: open_requests=0 hits=273988 resident_touches=273988
- CONTROL PASS belady >= every arm traceB 1%: 277726 vs {'lru-h2t': 244463, 'lru-t2h': 244510, 's3fifo': 267659, 'gate-only': 240069}
- CONTROL PASS belady prefix-closed after every request traceB 1%: open_requests=0 hits=277726 resident_touches=277726
- CONTROL PASS belady >= every arm traceB 2%: 278150 vs {'lru-h2t': 257186, 'lru-t2h': 257254, 's3fifo': 270631, 'gate-only': 257186}
- CONTROL PASS belady prefix-closed after every request traceB 2%: open_requests=0 hits=278150 resident_touches=278150
- CONTROL PASS belady >= every arm traceB 5%: 278150 vs {'lru-h2t': 267903, 'lru-t2h': 267903, 's3fifo': 273403, 'gate-only': 267903}
- CONTROL PASS belady prefix-closed after every request traceB 5%: open_requests=0 hits=278150 resident_touches=278150
- CONTROL PASS belady >= every arm traceB unbounded: 278150 vs {'lru-h2t': 278150, 'lru-t2h': 278150, 's3fifo': 278150, 'gate-only': 278150}
- CONTROL PASS belady prefix-closed after every request traceB unbounded: open_requests=0 hits=278150 resident_touches=278150
- CONTROL PASS unbounded traceA: hits {'lru-h2t': 207774, 'lru-t2h': 207774, 's3fifo': 207774, 'gate-only': 207774, 'belady': 207774}
- CONTROL PASS belady >= every arm traceA 1024: 123326 vs {'lru-h2t': 43047, 'lru-t2h': 43101, 's3fifo': 48526, 'gate-only': 55102}
- CONTROL PASS belady prefix-closed after every request traceA 1024: open_requests=0 hits=123326 resident_touches=123326
- CONTROL PASS belady >= every arm traceA 0.5%: 113302 vs {'lru-h2t': 40532, 'lru-t2h': 40593, 's3fifo': 45812, 'gate-only': 50761}
- CONTROL PASS belady prefix-closed after every request traceA 0.5%: open_requests=0 hits=113302 resident_touches=113302
- CONTROL PASS belady >= every arm traceA 1%: 144623 vs {'lru-h2t': 51524, 'lru-t2h': 51694, 's3fifo': 58491, 'gate-only': 63888}
- CONTROL PASS belady prefix-closed after every request traceA 1%: open_requests=0 hits=144623 resident_touches=144623
- CONTROL PASS belady >= every arm traceA 2%: 175561 vs {'lru-h2t': 82054, 'lru-t2h': 82364, 's3fifo': 83061, 'gate-only': 87852}
- CONTROL PASS belady prefix-closed after every request traceA 2%: open_requests=0 hits=175561 resident_touches=175561
- CONTROL PASS belady >= every arm traceA 5%: 202436 vs {'lru-h2t': 143136, 'lru-t2h': 143208, 's3fifo': 116387, 'gate-only': 143136}
- CONTROL PASS belady prefix-closed after every request traceA 5%: open_requests=0 hits=202436 resident_touches=202436
- CONTROL PASS belady >= every arm traceA unbounded: 207774 vs {'lru-h2t': 207774, 'lru-t2h': 207774, 's3fifo': 207774, 'gate-only': 207774}
- CONTROL PASS belady prefix-closed after every request traceA unbounded: open_requests=0 hits=207774 resident_touches=207774
- CONTROL PASS unbounded coder: hits {'lru-h2t': 624718, 'lru-t2h': 624718, 's3fifo': 624718, 'gate-only': 624718, 'belady': 624718}
- CONTROL PASS belady >= every arm coder 1024: 445557 vs {'lru-h2t': 312367, 'lru-t2h': 313646, 's3fifo': 334100, 'gate-only': 217296}
- CONTROL PASS belady prefix-closed after every request coder 1024: open_requests=0 hits=445557 resident_touches=445557
- CONTROL PASS belady >= every arm coder 0.5%: 480292 vs {'lru-h2t': 338618, 'lru-t2h': 339387, 's3fifo': 347386, 'gate-only': 252529}
- CONTROL PASS belady prefix-closed after every request coder 0.5%: open_requests=0 hits=480292 resident_touches=480292
- CONTROL PASS belady >= every arm coder 1%: 532974 vs {'lru-h2t': 377305, 'lru-t2h': 377567, 's3fifo': 375919, 'gate-only': 323511}
- CONTROL PASS belady prefix-closed after every request coder 1%: open_requests=0 hits=532974 resident_touches=532974
- CONTROL PASS belady >= every arm coder 2%: 579034 vs {'lru-h2t': 433577, 'lru-t2h': 433724, 's3fifo': 421160, 'gate-only': 433577}
- CONTROL PASS belady prefix-closed after every request coder 2%: open_requests=0 hits=579034 resident_touches=579034
- CONTROL PASS belady >= every arm coder 5%: 619427 vs {'lru-h2t': 519403, 'lru-t2h': 519529, 's3fifo': 477474, 'gate-only': 519403}
- CONTROL PASS belady prefix-closed after every request coder 5%: open_requests=0 hits=619427 resident_touches=619427
- CONTROL PASS belady >= every arm coder unbounded: 624718 vs {'lru-h2t': 624718, 'lru-t2h': 624718, 's3fifo': 624718, 'gate-only': 624718}
- CONTROL PASS belady prefix-closed after every request coder unbounded: open_requests=0 hits=624718 resident_touches=624718
- CONTROL PASS unbounded thinking: hits {'lru-h2t': 88966, 'lru-t2h': 88966, 's3fifo': 88966, 'gate-only': 88966, 'belady': 88966}
- CONTROL PASS belady >= every arm thinking 1024: 87321 vs {'lru-h2t': 69845, 'lru-t2h': 70280, 's3fifo': 68536, 'gate-only': 64990}
- CONTROL PASS belady prefix-closed after every request thinking 1024: open_requests=0 hits=87321 resident_touches=87321
- CONTROL PASS belady >= every arm thinking 0.5%: 83309 vs {'lru-h2t': 60883, 'lru-t2h': 61533, 's3fifo': 62804, 'gate-only': 55156}
- CONTROL PASS belady prefix-closed after every request thinking 0.5%: open_requests=0 hits=83309 resident_touches=83309
- CONTROL PASS belady >= every arm thinking 1%: 87543 vs {'lru-h2t': 70611, 'lru-t2h': 70745, 's3fifo': 68654, 'gate-only': 66134}
- CONTROL PASS belady prefix-closed after every request thinking 1%: open_requests=0 hits=87543 resident_touches=87543
- CONTROL PASS belady >= every arm thinking 2%: 88966 vs {'lru-h2t': 76780, 'lru-t2h': 76842, 's3fifo': 73100, 'gate-only': 76118}
- CONTROL PASS belady prefix-closed after every request thinking 2%: open_requests=0 hits=88966 resident_touches=88966
- CONTROL PASS belady >= every arm thinking 5%: 88966 vs {'lru-h2t': 82760, 'lru-t2h': 82760, 's3fifo': 78413, 'gate-only': 82760}
- CONTROL PASS belady prefix-closed after every request thinking 5%: open_requests=0 hits=88966 resident_touches=88966
- CONTROL PASS belady >= every arm thinking unbounded: 88966 vs {'lru-h2t': 88966, 'lru-t2h': 88966, 's3fifo': 88966, 'gate-only': 88966}
- CONTROL PASS belady prefix-closed after every request thinking unbounded: open_requests=0 hits=88966 resident_touches=88966
- CONTROL PASS unbounded w0628: hits {'lru-h2t': 24435639, 'lru-t2h': 24435639, 's3fifo': 24435639, 'gate-only': 24435639, 'belady': 24435639}
- CONTROL PASS belady >= every arm w0628 1024: 19371689 vs {'lru-h2t': 12791048, 'lru-t2h': 16888991, 's3fifo': 12652454, 'gate-only': 12259172}
- CONTROL PASS belady prefix-closed after every request w0628 1024: open_requests=0 hits=19371689 resident_touches=19371689
- CONTROL PASS belady >= every arm w0628 0.5%: 23413349 vs {'lru-h2t': 20874538, 'lru-t2h': 22631640, 's3fifo': 20225838, 'gate-only': 20551385}
- CONTROL PASS belady prefix-closed after every request w0628 0.5%: open_requests=0 hits=23413349 resident_touches=23413349
- CONTROL PASS belady >= every arm w0628 1%: 24384901 vs {'lru-h2t': 24226257, 'lru-t2h': 24288791, 's3fifo': 23856619, 'gate-only': 24234546}
- CONTROL PASS belady prefix-closed after every request w0628 1%: open_requests=0 hits=24384901 resident_touches=24384901
- CONTROL PASS belady >= every arm w0628 2%: 24433575 vs {'lru-h2t': 24379441, 'lru-t2h': 24380946, 's3fifo': 24281589, 'gate-only': 24379441}
- CONTROL PASS belady prefix-closed after every request w0628 2%: open_requests=0 hits=24433575 resident_touches=24433575
- CONTROL PASS belady >= every arm w0628 5%: 24435639 vs {'lru-h2t': 24416603, 'lru-t2h': 24416782, 's3fifo': 24409674, 'gate-only': 24416603}
- CONTROL PASS belady prefix-closed after every request w0628 5%: open_requests=0 hits=24435639 resident_touches=24435639
- CONTROL PASS belady >= every arm w0628 unbounded: 24435639 vs {'lru-h2t': 24435639, 'lru-t2h': 24435639, 's3fifo': 24435639, 'gate-only': 24435639}
- CONTROL PASS belady prefix-closed after every request w0628 unbounded: open_requests=0 hits=24435639 resident_touches=24435639
- CONTROL PASS unbounded w0607: hits {'lru-h2t': 2575982, 'lru-t2h': 2575982, 's3fifo': 2575982, 'gate-only': 2575982, 'belady': 2575982}
- CONTROL PASS belady >= every arm w0607 1024: 2565244 vs {'lru-h2t': 2511270, 'lru-t2h': 2553772, 's3fifo': 2461270, 'gate-only': 2513220}
- CONTROL PASS belady prefix-closed after every request w0607 1024: open_requests=0 hits=2565244 resident_touches=2565244
- CONTROL PASS belady >= every arm w0607 0.5%: 1570047 vs {'lru-h2t': 176874, 'lru-t2h': 1540011, 's3fifo': 174920, 'gate-only': 171520}
- CONTROL PASS belady prefix-closed after every request w0607 0.5%: open_requests=0 hits=1570047 resident_touches=1570047
- CONTROL PASS belady >= every arm w0607 1%: 2444719 vs {'lru-h2t': 1892838, 'lru-t2h': 2405701, 's3fifo': 1827218, 'gate-only': 1886804}
- CONTROL PASS belady prefix-closed after every request w0607 1%: open_requests=0 hits=2444719 resident_touches=2444719
- CONTROL PASS belady >= every arm w0607 2%: 2564764 vs {'lru-h2t': 2511270, 'lru-t2h': 2552911, 's3fifo': 2458175, 'gate-only': 2513032}
- CONTROL PASS belady prefix-closed after every request w0607 2%: open_requests=0 hits=2564764 resident_touches=2564764
- CONTROL PASS belady >= every arm w0607 5%: 2575982 vs {'lru-h2t': 2573075, 'lru-t2h': 2573654, 's3fifo': 2550757, 'gate-only': 2573075}
- CONTROL PASS belady prefix-closed after every request w0607 5%: open_requests=0 hits=2575982 resident_touches=2575982
- CONTROL PASS belady >= every arm w0607 unbounded: 2575982 vs {'lru-h2t': 2575982, 'lru-t2h': 2575982, 's3fifo': 2575982, 'gate-only': 2575982}
- CONTROL PASS belady prefix-closed after every request w0607 unbounded: open_requests=0 hits=2575982 resident_touches=2575982

## Chunk hit ratio (%) per arm

| trace | cap | chunks | lru-h2t | lru-t2h | s3fifo | gate-only | belady |
|---|---|---|---|---|---|---|---|
| traceB | 1024 | 1024 | 40.935 | 40.961 | 48.991 | 39.335 | 51.396 |
| traceB | 0.5% | 1254 | 42.335 | 42.361 | 49.506 | 40.689 | 51.780 |
| traceB | 1% | 2509 | 46.200 | 46.209 | 50.584 | 45.370 | 52.486 |
| traceB | 2% | 5019 | 48.605 | 48.617 | 51.145 | 48.605 | 52.566 |
| traceB | 5% | 12549 | 50.630 | 50.630 | 51.669 | 50.630 | 52.566 |
| traceB | unbounded | inf | 52.566 | 52.566 | 52.566 | 52.566 | 52.566 |
| traceA | 1024 | 1024 | 11.608 | 11.622 | 13.085 | 14.859 | 33.255 |
| traceA | 0.5% | 815 | 10.930 | 10.946 | 12.353 | 13.688 | 30.552 |
| traceA | 1% | 1630 | 13.894 | 13.940 | 15.772 | 17.228 | 38.998 |
| traceA | 2% | 3261 | 22.126 | 22.210 | 22.398 | 23.690 | 47.341 |
| traceA | 5% | 8153 | 38.597 | 38.617 | 31.384 | 38.597 | 54.588 |
| traceA | unbounded | inf | 56.027 | 56.027 | 56.027 | 56.027 | 56.027 |
| coder | 1024 | 1024 | 33.062 | 33.197 | 35.362 | 22.999 | 47.159 |
| coder | 0.5% | 1600 | 35.841 | 35.922 | 36.769 | 26.729 | 50.836 |
| coder | 1% | 3200 | 39.935 | 39.963 | 39.789 | 34.242 | 56.412 |
| coder | 2% | 6401 | 45.891 | 45.907 | 44.577 | 45.891 | 61.287 |
| coder | 5% | 16003 | 54.975 | 54.989 | 50.538 | 54.975 | 65.562 |
| coder | unbounded | inf | 66.122 | 66.122 | 66.122 | 66.122 | 66.122 |
| thinking | 1024 | 1024 | 35.641 | 35.863 | 34.973 | 33.164 | 44.559 |
| thinking | 0.5% | 535 | 31.068 | 31.400 | 32.048 | 28.145 | 42.512 |
| thinking | 1% | 1070 | 36.032 | 36.100 | 35.033 | 33.747 | 44.672 |
| thinking | 2% | 2140 | 39.180 | 39.212 | 37.302 | 38.842 | 45.398 |
| thinking | 5% | 5350 | 42.231 | 42.231 | 40.013 | 42.231 | 45.398 |
| thinking | unbounded | inf | 45.398 | 45.398 | 45.398 | 45.398 | 45.398 |
| w0628 | 1024 | 1024 | 51.422 | 67.897 | 50.865 | 49.284 | 77.878 |
| w0628 | 0.5% | 2194 | 83.920 | 90.983 | 81.312 | 82.620 | 94.126 |
| w0628 | 1% | 4388 | 97.394 | 97.645 | 95.908 | 97.427 | 98.032 |
| w0628 | 2% | 8776 | 98.010 | 98.016 | 97.616 | 98.010 | 98.227 |
| w0628 | 5% | 21941 | 98.159 | 98.160 | 98.131 | 98.159 | 98.236 |
| w0628 | unbounded | inf | 98.236 | 98.236 | 98.236 | 98.236 | 98.236 |
| w0607 | 1024 | 1024 | 95.601 | 97.219 | 93.698 | 95.675 | 97.656 |
| w0607 | 0.5% | 254 | 6.733 | 58.626 | 6.659 | 6.530 | 59.770 |
| w0607 | 1% | 508 | 72.058 | 91.582 | 69.560 | 71.829 | 93.068 |
| w0607 | 2% | 1016 | 95.601 | 97.186 | 93.580 | 95.668 | 97.638 |
| w0607 | 5% | 2541 | 97.954 | 97.976 | 97.104 | 97.954 | 98.065 |
| w0607 | unbounded | inf | 98.065 | 98.065 | 98.065 | 98.065 | 98.065 |

## Differences (pp) and share of the Belady gap (belady − lru-h2t)

Share = (arm − lru-h2t) / (belady − lru-h2t). lru-t2h's share is the part of the gap that is touch order.

| trace | cap | belady − h2t | belady − t2h | t2h − h2t | s3fifo − h2t | gate − h2t | s3fifo − gate | t2h share | s3fifo share | gate share |
|---|---|---|---|---|---|---|---|---|---|---|
| traceB | 1024 | +10.461 | +10.435 | +0.026 | +8.056 | -1.600 | +9.656 | 0.2% | 77.0% | -15.3% |
| traceB | 0.5% | +9.445 | +9.418 | +0.027 | +7.171 | -1.646 | +8.817 | 0.3% | 75.9% | -17.4% |
| traceB | 1% | +6.286 | +6.277 | +0.009 | +4.384 | -0.830 | +5.214 | 0.1% | 69.7% | -13.2% |
| traceB | 2% | +3.962 | +3.949 | +0.013 | +2.541 | +0.000 | +2.541 | 0.3% | 64.1% | 0.0% |
| traceB | 5% | +1.937 | +1.937 | +0.000 | +1.039 | +0.000 | +1.039 | 0.0% | 53.7% | 0.0% |
| traceA | 1024 | +21.648 | +21.633 | +0.015 | +1.477 | +3.251 | -1.773 | 0.1% | 6.8% | 15.0% |
| traceA | 0.5% | +19.623 | +19.606 | +0.016 | +1.424 | +2.758 | -1.335 | 0.1% | 7.3% | 14.1% |
| traceA | 1% | +25.105 | +25.059 | +0.046 | +1.879 | +3.334 | -1.455 | 0.2% | 7.5% | 13.3% |
| traceA | 2% | +25.215 | +25.131 | +0.084 | +0.272 | +1.563 | -1.292 | 0.3% | 1.1% | 6.2% |
| traceA | 5% | +15.991 | +15.971 | +0.019 | -7.213 | +0.000 | -7.213 | 0.1% | -45.1% | 0.0% |
| coder | 1024 | +14.097 | +13.962 | +0.135 | +2.300 | -10.063 | +12.363 | 1.0% | 16.3% | -71.4% |
| coder | 0.5% | +14.995 | +14.914 | +0.081 | +0.928 | -9.112 | +10.040 | 0.5% | 6.2% | -60.8% |
| coder | 1% | +16.477 | +16.449 | +0.028 | -0.147 | -5.694 | +5.547 | 0.2% | -0.9% | -34.6% |
| coder | 2% | +15.396 | +15.380 | +0.016 | -1.314 | +0.000 | -1.314 | 0.1% | -8.5% | 0.0% |
| coder | 5% | +10.587 | +10.574 | +0.013 | -4.438 | +0.000 | -4.438 | 0.1% | -41.9% | 0.0% |
| thinking | 1024 | +8.918 | +8.696 | +0.222 | -0.668 | -2.477 | +1.809 | 2.5% | -7.5% | -27.8% |
| thinking | 0.5% | +11.444 | +11.112 | +0.332 | +0.980 | -2.922 | +3.903 | 2.9% | 8.6% | -25.5% |
| thinking | 1% | +8.640 | +8.572 | +0.068 | -0.999 | -2.285 | +1.286 | 0.8% | -11.6% | -26.4% |
| thinking | 2% | +6.218 | +6.187 | +0.032 | -1.878 | -0.338 | -1.540 | 0.5% | -30.2% | -5.4% |
| thinking | 5% | +3.167 | +3.167 | +0.000 | -2.218 | +0.000 | -2.218 | 0.0% | -70.0% | 0.0% |
| w0628 | 1024 | +26.455 | +9.981 | +16.474 | -0.557 | -2.138 | +1.581 | 62.3% | -2.1% | -8.1% |
| w0628 | 0.5% | +10.206 | +3.143 | +7.064 | -2.608 | -1.299 | -1.309 | 69.2% | -25.6% | -12.7% |
| w0628 | 1% | +0.638 | +0.386 | +0.251 | -1.486 | +0.033 | -1.519 | 39.4% | -233.0% | 5.2% |
| w0628 | 2% | +0.218 | +0.212 | +0.006 | -0.393 | +0.000 | -0.393 | 2.8% | -180.8% | 0.0% |
| w0628 | 5% | +0.077 | +0.076 | +0.001 | -0.028 | +0.000 | -0.028 | 0.9% | -36.4% | 0.0% |
| w0607 | 1024 | +2.055 | +0.437 | +1.618 | -1.903 | +0.074 | -1.978 | 78.7% | -92.6% | 3.6% |
| w0607 | 0.5% | +53.037 | +1.143 | +51.893 | -0.074 | -0.204 | +0.129 | 97.8% | -0.1% | -0.4% |
| w0607 | 1% | +21.009 | +1.485 | +19.524 | -2.498 | -0.230 | -2.268 | 92.9% | -11.9% | -1.1% |
| w0607 | 2% | +2.036 | +0.451 | +1.585 | -2.021 | +0.067 | -2.088 | 77.8% | -99.3% | 3.3% |
| w0607 | 5% | +0.111 | +0.089 | +0.022 | -0.850 | +0.000 | -0.850 | 19.9% | -767.7% | 0.0% |

## Counters

| trace | cap | arm | hit chunks | stored | evictions | bypassed | suppressed | gate-on requests | requests left not prefix-closed | S3 moved to main | S3 ghost hits |
|---|---|---|---|---|---|---|---|---|---|---|---|
| traceB | 1024 | lru-h2t | 216,602 | 312,538 | 311,514 | 0 | 0 | 0 | 114,046 | 0 | 0 |
| traceB | 1024 | lru-t2h | 216,740 | 312,555 | 311,531 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | 1024 | s3fifo | 259,230 | 269,708 | 268,684 | 0 | 0 | 0 | 157,956 | 288 | 2,884 |
| traceB | 1024 | gate-only | 208,137 | 67,798 | 66,774 | 0 | 253,201 | 134,252 | 100,483 | 0 | 0 |
| traceB | 1024 | belady | 271,957 | 15,265 | 14,241 | 241,918 | 0 | 0 | 0 | 0 | 0 |
| traceB | 0.5% | lru-h2t | 224,010 | 305,130 | 303,876 | 0 | 0 | 0 | 113,923 | 0 | 0 |
| traceB | 0.5% | lru-t2h | 224,151 | 305,122 | 303,868 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | 0.5% | s3fifo | 261,955 | 266,542 | 265,288 | 0 | 0 | 0 | 150,877 | 299 | 2,708 |
| traceB | 0.5% | gate-only | 215,301 | 81,930 | 80,676 | 0 | 231,846 | 122,633 | 101,923 | 0 | 0 |
| traceB | 0.5% | belady | 273,988 | 15,390 | 14,136 | 239,762 | 0 | 0 | 0 | 0 | 0 |
| traceB | 1% | lru-h2t | 244,463 | 284,677 | 282,168 | 0 | 0 | 0 | 112,054 | 0 | 0 |
| traceB | 1% | lru-t2h | 244,510 | 284,667 | 282,158 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | 1% | s3fifo | 267,659 | 261,436 | 258,927 | 0 | 0 | 0 | 133,437 | 736 | 1,957 |
| traceB | 1% | gate-only | 240,069 | 178,003 | 175,494 | 0 | 110,972 | 59,791 | 107,510 | 0 | 0 |
| traceB | 1% | belady | 277,726 | 17,120 | 14,611 | 234,294 | 0 | 0 | 0 | 0 | 0 |
| traceB | 2% | lru-h2t | 257,186 | 271,954 | 266,935 | 0 | 0 | 0 | 110,057 | 0 | 0 |
| traceB | 2% | lru-t2h | 257,254 | 271,944 | 266,925 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | 2% | s3fifo | 270,631 | 258,502 | 253,483 | 0 | 0 | 0 | 159,097 | 1,045 | 1,420 |
| traceB | 2% | gate-only | 257,186 | 271,954 | 266,935 | 0 | 0 | 0 | 110,057 | 0 | 0 |
| traceB | 2% | belady | 278,150 | 22,651 | 17,632 | 228,339 | 0 | 0 | 0 | 0 | 0 |
| traceB | 5% | lru-h2t | 267,903 | 261,237 | 248,688 | 0 | 0 | 0 | 105,688 | 0 | 0 |
| traceB | 5% | lru-t2h | 267,903 | 261,238 | 248,689 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | 5% | s3fifo | 273,403 | 255,730 | 243,181 | 0 | 0 | 0 | 163,306 | 1,632 | 1,311 |
| traceB | 5% | gate-only | 267,903 | 261,237 | 248,688 | 0 | 0 | 0 | 105,688 | 0 | 0 |
| traceB | 5% | belady | 278,150 | 39,536 | 26,987 | 211,454 | 0 | 0 | 0 | 0 | 0 |
| traceB | unbounded | lru-h2t | 278,150 | 250,990 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | unbounded | lru-t2h | 278,150 | 250,990 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | unbounded | s3fifo | 278,150 | 250,990 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | unbounded | gate-only | 278,150 | 250,990 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceB | unbounded | belady | 278,150 | 250,990 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | 1024 | lru-h2t | 43,047 | 327,797 | 326,773 | 0 | 0 | 0 | 38,928 | 0 | 0 |
| traceA | 1024 | lru-t2h | 43,101 | 327,833 | 326,809 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | 1024 | s3fifo | 48,526 | 322,273 | 321,249 | 0 | 0 | 0 | 42,456 | 99 | 4,195 |
| traceA | 1024 | gate-only | 55,102 | 69,787 | 68,763 | 0 | 245,726 | 33,145 | 36,909 | 0 | 0 |
| traceA | 1024 | belady | 123,326 | 98,466 | 97,442 | 149,052 | 0 | 0 | 0 | 0 | 0 |
| traceA | 0.5% | lru-h2t | 40,532 | 330,312 | 329,497 | 0 | 0 | 0 | 38,849 | 0 | 0 |
| traceA | 0.5% | lru-t2h | 40,593 | 330,317 | 329,502 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | 0.5% | s3fifo | 45,812 | 325,004 | 324,189 | 0 | 0 | 0 | 42,632 | 74 | 2,531 |
| traceA | 0.5% | gate-only | 50,761 | 58,613 | 57,798 | 0 | 261,356 | 35,080 | 38,171 | 0 | 0 |
| traceA | 0.5% | belady | 113,302 | 93,407 | 92,592 | 164,135 | 0 | 0 | 0 | 0 | 0 |
| traceA | 1% | lru-h2t | 51,524 | 319,320 | 317,690 | 0 | 0 | 0 | 38,805 | 0 | 0 |
| traceA | 1% | lru-t2h | 51,694 | 319,346 | 317,716 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | 1% | s3fifo | 58,491 | 312,253 | 310,623 | 0 | 0 | 0 | 42,538 | 190 | 10,970 |
| traceA | 1% | gate-only | 63,888 | 111,428 | 109,798 | 0 | 195,180 | 26,600 | 38,730 | 0 | 0 |
| traceA | 1% | belady | 144,623 | 107,164 | 105,534 | 119,057 | 0 | 0 | 0 | 0 | 0 |
| traceA | 2% | lru-h2t | 82,054 | 288,790 | 285,529 | 0 | 0 | 0 | 38,303 | 0 | 0 |
| traceA | 2% | lru-t2h | 82,364 | 288,838 | 285,577 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | 2% | s3fifo | 83,061 | 287,555 | 284,294 | 0 | 0 | 0 | 42,183 | 611 | 34,682 |
| traceA | 2% | gate-only | 87,852 | 223,445 | 220,184 | 0 | 59,486 | 7,902 | 38,281 | 0 | 0 |
| traceA | 2% | belady | 175,561 | 111,136 | 107,875 | 84,147 | 0 | 0 | 0 | 0 | 0 |
| traceA | 5% | lru-h2t | 143,136 | 227,708 | 219,555 | 0 | 0 | 0 | 37,290 | 0 | 0 |
| traceA | 5% | lru-t2h | 143,208 | 227,707 | 219,554 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | 5% | s3fifo | 116,387 | 253,835 | 245,682 | 0 | 0 | 0 | 41,185 | 2,738 | 57,032 |
| traceA | 5% | gate-only | 143,136 | 227,708 | 219,555 | 0 | 0 | 0 | 37,290 | 0 | 0 |
| traceA | 5% | belady | 202,436 | 111,264 | 103,111 | 57,144 | 0 | 0 | 0 | 0 | 0 |
| traceA | unbounded | lru-h2t | 207,774 | 163,070 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | unbounded | lru-t2h | 207,774 | 163,070 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | unbounded | s3fifo | 207,774 | 163,070 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | unbounded | gate-only | 207,774 | 163,070 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| traceA | unbounded | belady | 207,774 | 163,070 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | 1024 | lru-h2t | 312,367 | 632,423 | 631,399 | 0 | 0 | 0 | 40,576 | 0 | 0 |
| coder | 1024 | lru-t2h | 313,646 | 632,519 | 631,495 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | 1024 | s3fifo | 334,100 | 609,992 | 608,968 | 0 | 0 | 0 | 42,859 | 236 | 33,056 |
| coder | 1024 | gate-only | 217,296 | 74,007 | 72,983 | 0 | 652,507 | 38,220 | 40,710 | 0 | 0 |
| coder | 1024 | belady | 445,557 | 174,422 | 173,398 | 324,811 | 0 | 0 | 0 | 0 | 0 |
| coder | 0.5% | lru-h2t | 338,618 | 606,172 | 604,572 | 0 | 0 | 0 | 40,561 | 0 | 0 |
| coder | 0.5% | lru-t2h | 339,387 | 606,127 | 604,527 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | 0.5% | s3fifo | 347,386 | 596,332 | 594,732 | 0 | 0 | 0 | 42,831 | 618 | 34,766 |
| coder | 0.5% | gate-only | 252,529 | 108,063 | 106,463 | 0 | 584,086 | 35,645 | 41,379 | 0 | 0 |
| coder | 0.5% | belady | 480,292 | 190,519 | 188,919 | 273,979 | 0 | 0 | 0 | 0 | 0 |
| coder | 1% | lru-h2t | 377,305 | 567,485 | 564,285 | 0 | 0 | 0 | 40,373 | 0 | 0 |
| coder | 1% | lru-t2h | 377,567 | 567,545 | 564,345 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | 1% | s3fifo | 375,919 | 566,770 | 563,570 | 0 | 0 | 0 | 42,773 | 3,035 | 44,244 |
| coder | 1% | gate-only | 323,511 | 203,812 | 200,612 | 0 | 417,213 | 27,642 | 39,928 | 0 | 0 |
| coder | 1% | belady | 532,974 | 201,202 | 198,002 | 210,614 | 0 | 0 | 0 | 0 | 0 |
| coder | 2% | lru-h2t | 433,577 | 511,213 | 504,812 | 0 | 0 | 0 | 40,098 | 0 | 0 |
| coder | 2% | lru-t2h | 433,724 | 511,356 | 504,955 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | 2% | s3fifo | 421,160 | 522,530 | 516,129 | 0 | 0 | 0 | 42,511 | 10,863 | 63,924 |
| coder | 2% | gate-only | 433,577 | 511,213 | 504,812 | 0 | 0 | 0 | 40,098 | 0 | 0 |
| coder | 2% | belady | 579,034 | 199,367 | 192,966 | 166,389 | 0 | 0 | 0 | 0 | 0 |
| coder | 5% | lru-h2t | 519,403 | 425,387 | 409,384 | 0 | 0 | 0 | 39,168 | 0 | 0 |
| coder | 5% | lru-t2h | 519,529 | 425,388 | 409,385 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | 5% | s3fifo | 477,474 | 465,945 | 449,942 | 0 | 0 | 0 | 41,483 | 18,139 | 81,493 |
| coder | 5% | gate-only | 519,403 | 425,387 | 409,384 | 0 | 0 | 0 | 39,168 | 0 | 0 |
| coder | 5% | belady | 619,427 | 196,478 | 180,475 | 128,885 | 0 | 0 | 0 | 0 | 0 |
| coder | unbounded | lru-h2t | 624,718 | 320,072 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | unbounded | lru-t2h | 624,718 | 320,072 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | unbounded | s3fifo | 624,718 | 320,072 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | unbounded | gate-only | 624,718 | 320,072 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| coder | unbounded | belady | 624,718 | 320,072 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | 1024 | lru-h2t | 69,845 | 126,123 | 125,099 | 0 | 0 | 0 | 10,187 | 0 | 0 |
| thinking | 1024 | lru-t2h | 70,280 | 126,261 | 125,237 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | 1024 | s3fifo | 68,536 | 127,171 | 126,147 | 0 | 0 | 0 | 10,695 | 526 | 8,653 |
| thinking | 1024 | gate-only | 64,990 | 67,190 | 66,166 | 0 | 63,756 | 4,862 | 10,218 | 0 | 0 |
| thinking | 1024 | belady | 87,321 | 31,385 | 30,361 | 77,262 | 0 | 0 | 0 | 0 | 0 |
| thinking | 0.5% | lru-h2t | 60,883 | 135,085 | 134,550 | 0 | 0 | 0 | 10,171 | 0 | 0 |
| thinking | 0.5% | lru-t2h | 61,533 | 135,140 | 134,605 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | 0.5% | s3fifo | 62,804 | 132,734 | 132,199 | 0 | 0 | 0 | 10,726 | 125 | 7,727 |
| thinking | 0.5% | gate-only | 55,156 | 36,153 | 35,618 | 0 | 104,330 | 7,819 | 10,546 | 0 | 0 |
| thinking | 0.5% | belady | 83,309 | 29,175 | 28,640 | 83,484 | 0 | 0 | 0 | 0 | 0 |
| thinking | 1% | lru-h2t | 70,611 | 125,357 | 124,287 | 0 | 0 | 0 | 10,156 | 0 | 0 |
| thinking | 1% | lru-t2h | 70,745 | 125,426 | 124,356 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | 1% | s3fifo | 68,654 | 126,958 | 125,888 | 0 | 0 | 0 | 10,693 | 580 | 8,568 |
| thinking | 1% | gate-only | 66,134 | 70,692 | 69,622 | 0 | 59,052 | 4,563 | 10,420 | 0 | 0 |
| thinking | 1% | belady | 87,543 | 31,548 | 30,478 | 76,877 | 0 | 0 | 0 | 0 | 0 |
| thinking | 2% | lru-h2t | 76,780 | 119,188 | 117,048 | 0 | 0 | 0 | 10,009 | 0 | 0 |
| thinking | 2% | lru-t2h | 76,842 | 119,198 | 117,058 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | 2% | s3fifo | 73,100 | 122,374 | 120,234 | 0 | 0 | 0 | 10,513 | 1,641 | 7,488 |
| thinking | 2% | gate-only | 76,118 | 109,598 | 107,458 | 0 | 10,252 | 621 | 10,067 | 0 | 0 |
| thinking | 2% | belady | 88,966 | 32,727 | 30,587 | 74,275 | 0 | 0 | 0 | 0 | 0 |
| thinking | 5% | lru-h2t | 82,760 | 113,208 | 107,858 | 0 | 0 | 0 | 9,557 | 0 | 0 |
| thinking | 5% | lru-t2h | 82,760 | 113,209 | 107,859 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | 5% | s3fifo | 78,413 | 117,211 | 111,861 | 0 | 0 | 0 | 9,961 | 3,599 | 6,181 |
| thinking | 5% | gate-only | 82,760 | 113,208 | 107,858 | 0 | 0 | 0 | 9,557 | 0 | 0 |
| thinking | 5% | belady | 88,966 | 36,077 | 30,727 | 70,925 | 0 | 0 | 0 | 0 | 0 |
| thinking | unbounded | lru-h2t | 88,966 | 107,002 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | unbounded | lru-t2h | 88,966 | 107,002 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | unbounded | s3fifo | 88,966 | 107,002 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | unbounded | gate-only | 88,966 | 107,002 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| thinking | unbounded | belady | 88,966 | 107,002 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 1024 | lru-h2t | 12,791,048 | 12,083,430 | 12,082,406 | 0 | 0 | 0 | 48,428 | 0 | 0 |
| w0628 | 1024 | lru-t2h | 16,888,991 | 12,113,031 | 12,112,007 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 1024 | s3fifo | 12,652,454 | 8,926,243 | 8,925,297 | 0 | 0 | 0 | 47,757 | 192,098 | 1,909,518 |
| w0628 | 1024 | gate-only | 12,259,172 | 2,747,979 | 2,746,955 | 0 | 6,299,853 | 22,042 | 48,397 | 0 | 0 |
| w0628 | 1024 | belady | 19,371,689 | 1,500,141 | 1,499,117 | 4,002,648 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 0.5% | lru-h2t | 20,874,538 | 3,999,940 | 3,997,746 | 0 | 0 | 0 | 48,291 | 0 | 0 |
| w0628 | 0.5% | lru-t2h | 22,631,640 | 4,018,121 | 4,015,927 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 0.5% | s3fifo | 20,225,838 | 3,044,899 | 3,042,892 | 0 | 0 | 0 | 47,753 | 294,924 | 910,165 |
| w0628 | 0.5% | gate-only | 20,551,385 | 1,765,212 | 1,763,018 | 0 | 1,239,607 | 5,637 | 48,268 | 0 | 0 |
| w0628 | 0.5% | belady | 23,413,349 | 808,645 | 806,451 | 652,484 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 1% | lru-h2t | 24,226,257 | 648,221 | 643,833 | 0 | 0 | 0 | 47,806 | 0 | 0 |
| w0628 | 1% | lru-t2h | 24,288,791 | 648,919 | 644,531 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 1% | s3fifo | 23,856,619 | 705,374 | 701,393 | 0 | 0 | 0 | 47,620 | 303,780 | 127,854 |
| w0628 | 1% | gate-only | 24,234,546 | 633,053 | 628,665 | 0 | 4,993 | 100 | 47,806 | 0 | 0 |
| w0628 | 1% | belady | 24,384,901 | 403,504 | 399,116 | 86,073 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 2% | lru-h2t | 24,379,441 | 495,037 | 486,261 | 0 | 0 | 0 | 47,200 | 0 | 0 |
| w0628 | 2% | lru-t2h | 24,380,946 | 494,968 | 486,192 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 2% | s3fifo | 24,281,589 | 513,644 | 504,929 | 0 | 0 | 0 | 47,387 | 307,560 | 31,630 |
| w0628 | 2% | gate-only | 24,379,441 | 495,037 | 486,261 | 0 | 0 | 0 | 47,200 | 0 | 0 |
| w0628 | 2% | belady | 24,433,575 | 364,908 | 356,132 | 75,995 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 5% | lru-h2t | 24,416,603 | 457,875 | 435,934 | 0 | 0 | 0 | 45,497 | 0 | 0 |
| w0628 | 5% | lru-t2h | 24,416,782 | 457,846 | 435,905 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | 5% | s3fifo | 24,409,674 | 458,472 | 436,535 | 0 | 0 | 0 | 45,682 | 304,788 | 7,199 |
| w0628 | 5% | gate-only | 24,416,603 | 457,875 | 435,934 | 0 | 0 | 0 | 45,497 | 0 | 0 |
| w0628 | 5% | belady | 24,435,639 | 364,383 | 342,442 | 74,456 | 0 | 0 | 0 | 0 | 0 |
| w0628 | unbounded | lru-h2t | 24,435,639 | 438,839 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | unbounded | lru-t2h | 24,435,639 | 438,839 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | unbounded | s3fifo | 24,435,639 | 438,839 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | unbounded | gate-only | 24,435,639 | 438,839 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0628 | unbounded | belady | 24,435,639 | 438,839 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 1024 | lru-h2t | 2,511,270 | 115,548 | 114,524 | 0 | 0 | 0 | 6,799 | 0 | 0 |
| w0607 | 1024 | lru-t2h | 2,553,772 | 115,582 | 114,558 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 1024 | s3fifo | 2,461,270 | 104,209 | 103,204 | 0 | 0 | 0 | 6,797 | 33,729 | 31,772 |
| w0607 | 1024 | gate-only | 2,513,220 | 75,274 | 74,250 | 0 | 10,323 | 163 | 6,799 | 0 | 0 |
| w0607 | 1024 | belady | 2,565,244 | 53,620 | 52,596 | 7,954 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 0.5% | lru-h2t | 176,874 | 2,449,944 | 2,449,690 | 0 | 0 | 0 | 6,829 | 0 | 0 |
| w0607 | 0.5% | lru-t2h | 1,540,011 | 2,456,964 | 2,456,710 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 0.5% | s3fifo | 174,920 | 2,022,629 | 2,022,375 | 0 | 0 | 0 | 6,797 | 4,103 | 329,103 |
| w0607 | 0.5% | gate-only | 171,520 | 365,677 | 365,423 | 0 | 913,113 | 4,955 | 6,818 | 0 | 0 |
| w0607 | 0.5% | belady | 1,570,047 | 45,208 | 44,954 | 1,011,563 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 1% | lru-h2t | 1,892,838 | 733,980 | 733,472 | 0 | 0 | 0 | 6,812 | 0 | 0 |
| w0607 | 1% | lru-t2h | 2,405,701 | 742,554 | 742,046 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 1% | s3fifo | 1,827,218 | 391,820 | 391,312 | 0 | 0 | 0 | 6,527 | 24,763 | 127,310 |
| w0607 | 1% | gate-only | 1,886,804 | 172,310 | 171,802 | 0 | 138,792 | 1,209 | 6,793 | 0 | 0 |
| w0607 | 1% | belady | 2,444,719 | 66,782 | 66,274 | 115,317 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 2% | lru-h2t | 2,511,270 | 115,548 | 114,532 | 0 | 0 | 0 | 6,805 | 0 | 0 |
| w0607 | 2% | lru-t2h | 2,552,911 | 115,582 | 114,566 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 2% | s3fifo | 2,458,175 | 103,530 | 102,531 | 0 | 0 | 0 | 6,748 | 33,650 | 31,412 |
| w0607 | 2% | gate-only | 2,513,032 | 75,441 | 74,425 | 0 | 10,912 | 164 | 6,805 | 0 | 0 |
| w0607 | 2% | belady | 2,564,764 | 53,754 | 52,738 | 8,300 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 5% | lru-h2t | 2,573,075 | 53,743 | 51,202 | 0 | 0 | 0 | 6,513 | 0 | 0 |
| w0607 | 5% | lru-t2h | 2,573,654 | 53,688 | 51,147 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | 5% | s3fifo | 2,550,757 | 59,226 | 56,919 | 0 | 0 | 0 | 6,538 | 43,882 | 4,647 |
| w0607 | 5% | gate-only | 2,573,075 | 53,743 | 51,202 | 0 | 0 | 0 | 6,513 | 0 | 0 |
| w0607 | 5% | belady | 2,575,982 | 49,214 | 46,673 | 1,622 | 0 | 0 | 0 | 0 | 0 |
| w0607 | unbounded | lru-h2t | 2,575,982 | 50,836 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | unbounded | lru-t2h | 2,575,982 | 50,836 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | unbounded | s3fifo | 2,575,982 | 50,836 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | unbounded | gate-only | 2,575,982 | 50,836 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |
| w0607 | unbounded | belady | 2,575,982 | 50,836 | 0 | 0 | 0 | 0 | 0 | 0 | 0 |

## gate-only with trace time shifted by 0–4 s

| trace | cap | shift (s) | gate-only % | gate − h2t (pp) | s3fifo − gate (pp) | gate-on requests |
|---|---|---|---|---|---|---|
| traceB | 1024 | 0 | 39.335 | -1.600 | +9.656 | 134,252 |
| traceB | 1024 | 1 | 38.789 | -2.146 | +10.202 | 132,861 |
| traceB | 1024 | 2 | 38.598 | -2.337 | +10.393 | 132,230 |
| traceB | 1024 | 3 | 39.392 | -1.542 | +9.598 | 133,870 |
| traceB | 1024 | 4 | 39.320 | -1.614 | +9.670 | 132,741 |
| traceB | 0.5% | 0 | 40.689 | -1.646 | +8.817 | 122,633 |
| traceB | 0.5% | 1 | 40.642 | -1.693 | +8.864 | 123,225 |
| traceB | 0.5% | 2 | 40.650 | -1.684 | +8.855 | 123,534 |
| traceB | 0.5% | 3 | 40.728 | -1.607 | +8.778 | 123,317 |
| traceB | 0.5% | 4 | 40.549 | -1.786 | +8.957 | 123,159 |
| traceB | 1% | 0 | 45.370 | -0.830 | +5.214 | 59,791 |
| traceB | 1% | 1 | 45.385 | -0.815 | +5.198 | 58,407 |
| traceB | 1% | 2 | 45.461 | -0.739 | +5.123 | 58,362 |
| traceB | 1% | 3 | 45.572 | -0.628 | +5.012 | 57,710 |
| traceB | 1% | 4 | 45.482 | -0.718 | +5.101 | 59,493 |
| traceB | 2% | 0 | 48.605 | +0.000 | +2.541 | 0 |
| traceB | 2% | 1 | 48.605 | +0.000 | +2.541 | 0 |
| traceB | 2% | 2 | 48.605 | +0.000 | +2.541 | 0 |
| traceB | 2% | 3 | 48.605 | +0.000 | +2.541 | 0 |
| traceB | 2% | 4 | 48.605 | +0.000 | +2.541 | 0 |
| traceB | 5% | 0 | 50.630 | +0.000 | +1.039 | 0 |
| traceB | 5% | 1 | 50.630 | +0.000 | +1.039 | 0 |
| traceB | 5% | 2 | 50.630 | +0.000 | +1.039 | 0 |
| traceB | 5% | 3 | 50.630 | +0.000 | +1.039 | 0 |
| traceB | 5% | 4 | 50.630 | +0.000 | +1.039 | 0 |
| traceB | unbounded | 0 | 52.566 | +0.000 | +0.000 | 0 |
| traceB | unbounded | 1 | 52.566 | +0.000 | +0.000 | 0 |
| traceB | unbounded | 2 | 52.566 | +0.000 | +0.000 | 0 |
| traceB | unbounded | 3 | 52.566 | +0.000 | +0.000 | 0 |
| traceB | unbounded | 4 | 52.566 | +0.000 | +0.000 | 0 |
| traceA | 1024 | 0 | 14.859 | +3.251 | -1.773 | 33,145 |
| traceA | 1024 | 1 | 14.983 | +3.375 | -1.898 | 33,118 |
| traceA | 1024 | 2 | 14.966 | +3.358 | -1.881 | 33,167 |
| traceA | 1024 | 3 | 14.588 | +2.980 | -1.503 | 33,417 |
| traceA | 1024 | 4 | 14.893 | +3.285 | -1.807 | 33,373 |
| traceA | 0.5% | 0 | 13.688 | +2.758 | -1.335 | 35,080 |
| traceA | 0.5% | 1 | 13.479 | +2.549 | -1.125 | 34,872 |
| traceA | 0.5% | 2 | 13.449 | +2.519 | -1.095 | 35,294 |
| traceA | 0.5% | 3 | 13.397 | +2.467 | -1.043 | 35,282 |
| traceA | 0.5% | 4 | 13.363 | +2.433 | -1.010 | 35,136 |
| traceA | 1% | 0 | 17.228 | +3.334 | -1.455 | 26,600 |
| traceA | 1% | 1 | 17.248 | +3.355 | -1.476 | 26,815 |
| traceA | 1% | 2 | 17.426 | +3.532 | -1.653 | 26,595 |
| traceA | 1% | 3 | 17.342 | +3.448 | -1.569 | 26,626 |
| traceA | 1% | 4 | 17.558 | +3.664 | -1.786 | 26,818 |
| traceA | 2% | 0 | 23.690 | +1.563 | -1.292 | 7,902 |
| traceA | 2% | 1 | 23.598 | +1.472 | -1.201 | 7,422 |
| traceA | 2% | 2 | 23.388 | +1.262 | -0.990 | 7,502 |
| traceA | 2% | 3 | 23.618 | +1.492 | -1.220 | 7,578 |
| traceA | 2% | 4 | 23.510 | +1.383 | -1.112 | 7,474 |
| traceA | 5% | 0 | 38.597 | +0.000 | -7.213 | 0 |
| traceA | 5% | 1 | 38.597 | +0.000 | -7.213 | 0 |
| traceA | 5% | 2 | 38.597 | +0.000 | -7.213 | 0 |
| traceA | 5% | 3 | 38.597 | +0.000 | -7.213 | 0 |
| traceA | 5% | 4 | 38.597 | +0.000 | -7.213 | 0 |
| traceA | unbounded | 0 | 56.027 | +0.000 | +0.000 | 0 |
| traceA | unbounded | 1 | 56.027 | +0.000 | +0.000 | 0 |
| traceA | unbounded | 2 | 56.027 | +0.000 | +0.000 | 0 |
| traceA | unbounded | 3 | 56.027 | +0.000 | +0.000 | 0 |
| traceA | unbounded | 4 | 56.027 | +0.000 | +0.000 | 0 |
| coder | 1024 | 0 | 22.999 | -10.063 | +12.363 | 38,220 |
| coder | 1024 | 1 | 22.765 | -10.297 | +12.597 | 38,090 |
| coder | 1024 | 2 | 22.815 | -10.247 | +12.547 | 38,070 |
| coder | 1024 | 3 | 22.558 | -10.504 | +12.805 | 37,918 |
| coder | 1024 | 4 | 23.124 | -9.938 | +12.238 | 37,933 |
| coder | 0.5% | 0 | 26.729 | -9.112 | +10.040 | 35,645 |
| coder | 0.5% | 1 | 27.142 | -8.699 | +9.627 | 35,339 |
| coder | 0.5% | 2 | 27.005 | -8.836 | +9.764 | 35,530 |
| coder | 0.5% | 3 | 26.662 | -9.178 | +10.106 | 35,523 |
| coder | 0.5% | 4 | 26.981 | -8.860 | +9.788 | 35,426 |
| coder | 1% | 0 | 34.242 | -5.694 | +5.547 | 27,642 |
| coder | 1% | 1 | 34.915 | -5.020 | +4.873 | 27,230 |
| coder | 1% | 2 | 34.742 | -5.193 | +5.046 | 27,466 |
| coder | 1% | 3 | 34.135 | -5.800 | +5.654 | 27,598 |
| coder | 1% | 4 | 34.223 | -5.713 | +5.566 | 27,518 |
| coder | 2% | 0 | 45.891 | +0.000 | -1.314 | 0 |
| coder | 2% | 1 | 45.891 | +0.000 | -1.314 | 0 |
| coder | 2% | 2 | 45.891 | +0.000 | -1.314 | 0 |
| coder | 2% | 3 | 45.891 | +0.000 | -1.314 | 0 |
| coder | 2% | 4 | 45.891 | +0.000 | -1.314 | 0 |
| coder | 5% | 0 | 54.975 | +0.000 | -4.438 | 0 |
| coder | 5% | 1 | 54.975 | +0.000 | -4.438 | 0 |
| coder | 5% | 2 | 54.975 | +0.000 | -4.438 | 0 |
| coder | 5% | 3 | 54.975 | +0.000 | -4.438 | 0 |
| coder | 5% | 4 | 54.975 | +0.000 | -4.438 | 0 |
| coder | unbounded | 0 | 66.122 | +0.000 | +0.000 | 0 |
| coder | unbounded | 1 | 66.122 | +0.000 | +0.000 | 0 |
| coder | unbounded | 2 | 66.122 | +0.000 | +0.000 | 0 |
| coder | unbounded | 3 | 66.122 | +0.000 | +0.000 | 0 |
| coder | unbounded | 4 | 66.122 | +0.000 | +0.000 | 0 |
| thinking | 1024 | 0 | 33.164 | -2.477 | +1.809 | 4,862 |
| thinking | 1024 | 1 | 33.186 | -2.456 | +1.788 | 4,629 |
| thinking | 1024 | 2 | 33.257 | -2.384 | +1.716 | 4,653 |
| thinking | 1024 | 3 | 33.113 | -2.528 | +1.861 | 4,751 |
| thinking | 1024 | 4 | 33.663 | -1.978 | +1.310 | 4,809 |
| thinking | 0.5% | 0 | 28.145 | -2.922 | +3.903 | 7,819 |
| thinking | 0.5% | 1 | 27.994 | -3.074 | +4.054 | 7,917 |
| thinking | 0.5% | 2 | 28.702 | -2.366 | +3.346 | 7,829 |
| thinking | 0.5% | 3 | 28.663 | -2.404 | +3.385 | 7,870 |
| thinking | 0.5% | 4 | 28.304 | -2.764 | +3.744 | 7,813 |
| thinking | 1% | 0 | 33.747 | -2.285 | +1.286 | 4,563 |
| thinking | 1% | 1 | 33.680 | -2.351 | +1.353 | 4,373 |
| thinking | 1% | 2 | 33.560 | -2.472 | +1.474 | 4,421 |
| thinking | 1% | 3 | 33.389 | -2.643 | +1.644 | 4,437 |
| thinking | 1% | 4 | 33.827 | -2.205 | +1.206 | 4,427 |
| thinking | 2% | 0 | 38.842 | -0.338 | -1.540 | 621 |
| thinking | 2% | 1 | 38.957 | -0.223 | -1.655 | 621 |
| thinking | 2% | 2 | 38.934 | -0.245 | -1.632 | 547 |
| thinking | 2% | 3 | 38.934 | -0.245 | -1.632 | 552 |
| thinking | 2% | 4 | 38.947 | -0.233 | -1.645 | 538 |
| thinking | 5% | 0 | 42.231 | +0.000 | -2.218 | 0 |
| thinking | 5% | 1 | 42.231 | +0.000 | -2.218 | 0 |
| thinking | 5% | 2 | 42.231 | +0.000 | -2.218 | 0 |
| thinking | 5% | 3 | 42.231 | +0.000 | -2.218 | 0 |
| thinking | 5% | 4 | 42.231 | +0.000 | -2.218 | 0 |
| thinking | unbounded | 0 | 45.398 | +0.000 | +0.000 | 0 |
| thinking | unbounded | 1 | 45.398 | +0.000 | +0.000 | 0 |
| thinking | unbounded | 2 | 45.398 | +0.000 | +0.000 | 0 |
| thinking | unbounded | 3 | 45.398 | +0.000 | +0.000 | 0 |
| thinking | unbounded | 4 | 45.398 | +0.000 | +0.000 | 0 |
| w0628 | 1024 | 0 | 49.284 | -2.138 | +1.581 | 22,042 |
| w0628 | 1024 | 1 | 49.047 | -2.375 | +1.818 | 22,060 |
| w0628 | 1024 | 2 | 49.323 | -2.100 | +1.543 | 22,038 |
| w0628 | 1024 | 3 | 49.335 | -2.087 | +1.530 | 22,128 |
| w0628 | 1024 | 4 | 49.004 | -2.419 | +1.861 | 22,016 |
| w0628 | 0.5% | 0 | 82.620 | -1.299 | -1.309 | 5,637 |
| w0628 | 0.5% | 1 | 82.751 | -1.169 | -1.439 | 5,662 |
| w0628 | 0.5% | 2 | 82.658 | -1.262 | -1.346 | 5,582 |
| w0628 | 0.5% | 3 | 82.604 | -1.315 | -1.292 | 5,576 |
| w0628 | 0.5% | 4 | 82.620 | -1.299 | -1.309 | 5,634 |
| w0628 | 1% | 0 | 97.427 | +0.033 | -1.519 | 100 |
| w0628 | 1% | 1 | 97.427 | +0.033 | -1.519 | 103 |
| w0628 | 1% | 2 | 97.385 | -0.009 | -1.477 | 100 |
| w0628 | 1% | 3 | 97.385 | -0.009 | -1.477 | 99 |
| w0628 | 1% | 4 | 97.385 | -0.009 | -1.477 | 100 |
| w0628 | 2% | 0 | 98.010 | +0.000 | -0.393 | 0 |
| w0628 | 2% | 1 | 98.010 | +0.000 | -0.393 | 0 |
| w0628 | 2% | 2 | 98.010 | +0.000 | -0.393 | 0 |
| w0628 | 2% | 3 | 98.010 | +0.000 | -0.393 | 0 |
| w0628 | 2% | 4 | 98.010 | +0.000 | -0.393 | 0 |
| w0628 | 5% | 0 | 98.159 | +0.000 | -0.028 | 0 |
| w0628 | 5% | 1 | 98.159 | +0.000 | -0.028 | 0 |
| w0628 | 5% | 2 | 98.159 | +0.000 | -0.028 | 0 |
| w0628 | 5% | 3 | 98.159 | +0.000 | -0.028 | 0 |
| w0628 | 5% | 4 | 98.159 | +0.000 | -0.028 | 0 |
| w0628 | unbounded | 0 | 98.236 | +0.000 | +0.000 | 0 |
| w0628 | unbounded | 1 | 98.236 | +0.000 | +0.000 | 0 |
| w0628 | unbounded | 2 | 98.236 | +0.000 | +0.000 | 0 |
| w0628 | unbounded | 3 | 98.236 | +0.000 | +0.000 | 0 |
| w0628 | unbounded | 4 | 98.236 | +0.000 | +0.000 | 0 |
| w0607 | 1024 | 0 | 95.675 | +0.074 | -1.978 | 163 |
| w0607 | 1024 | 1 | 95.683 | +0.082 | -1.985 | 163 |
| w0607 | 1024 | 2 | 95.495 | -0.106 | -1.798 | 162 |
| w0607 | 1024 | 3 | 95.477 | -0.124 | -1.779 | 164 |
| w0607 | 1024 | 4 | 95.678 | +0.077 | -1.980 | 162 |
| w0607 | 0.5% | 0 | 6.530 | -0.204 | +0.129 | 4,955 |
| w0607 | 0.5% | 1 | 6.488 | -0.246 | +0.171 | 4,948 |
| w0607 | 0.5% | 2 | 6.502 | -0.232 | +0.157 | 4,950 |
| w0607 | 0.5% | 3 | 6.555 | -0.178 | +0.104 | 4,950 |
| w0607 | 0.5% | 4 | 6.555 | -0.178 | +0.104 | 4,947 |
| w0607 | 1% | 0 | 71.829 | -0.230 | -2.268 | 1,209 |
| w0607 | 1% | 1 | 71.261 | -0.797 | -1.701 | 1,213 |
| w0607 | 1% | 2 | 71.468 | -0.590 | -1.908 | 1,203 |
| w0607 | 1% | 3 | 71.222 | -0.836 | -1.662 | 1,211 |
| w0607 | 1% | 4 | 71.530 | -0.528 | -1.970 | 1,206 |
| w0607 | 2% | 0 | 95.668 | +0.067 | -2.088 | 164 |
| w0607 | 2% | 1 | 95.682 | +0.081 | -2.102 | 164 |
| w0607 | 2% | 2 | 95.485 | -0.116 | -1.905 | 164 |
| w0607 | 2% | 3 | 95.459 | -0.142 | -1.879 | 166 |
| w0607 | 2% | 4 | 95.671 | +0.070 | -2.091 | 163 |
| w0607 | 5% | 0 | 97.954 | +0.000 | -0.850 | 0 |
| w0607 | 5% | 1 | 97.954 | +0.000 | -0.850 | 0 |
| w0607 | 5% | 2 | 97.954 | +0.000 | -0.850 | 0 |
| w0607 | 5% | 3 | 97.954 | +0.000 | -0.850 | 0 |
| w0607 | 5% | 4 | 97.954 | +0.000 | -0.850 | 0 |
| w0607 | unbounded | 0 | 98.065 | +0.000 | +0.000 | 0 |
| w0607 | unbounded | 1 | 98.065 | +0.000 | +0.000 | 0 |
| w0607 | unbounded | 2 | 98.065 | +0.000 | +0.000 | 0 |
| w0607 | unbounded | 3 | 98.065 | +0.000 | +0.000 | 0 |
| w0607 | unbounded | 4 | 98.065 | +0.000 | +0.000 | 0 |

## Prediction verdicts (rules as filed)

- VERDICT P1 bound check: HOLDS (belady >= every arm in every cell; all controls pass)
- VERDICT P2 w0607 2% belady - lru-t2h = +0.451 pp: HOLDS (< 0.5 pp)
- VERDICT P3 traceB s3fifo - lru-h2t = 1024 +8.056, 0.5% +7.171, 1% +4.384, 2% +2.541, 5% +1.039 pp; s3fifo - gate-only at 1024 = +9.656 pp (shifts 1-4 s: +10.202, +10.393, +9.598, +9.670): HOLDS
- VERDICT P4 s3fifo - lru-h2t at 1024: coder +2.300 pp (paper +2.3), thinking -0.668 pp (paper -0.7): signs match
