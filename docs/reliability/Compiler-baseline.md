# Early standalone compiler baseline

These measurements predate the compiler repairs. See the [latest comparison](Incremental.md).

Three copies of a sample site were built with distinct filenames for copies of the same 816-byte article. Each site had a first build, an unchanged repeat and a rebuild after appending 41 bytes of prose to one file.

| Posts | First build | Unchanged repeat | 41-byte edit | Peak RSS on first build | Peak RSS after edit | Generated site | Local Krate working data |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 3 | 0.93 s | 0.69 s | 0.73 s | 493 MiB | 279 MiB | 1.76 MiB | 1.59 MiB |
| 53 | 2.39 s | 0.89 s | 2.21 s | 1,702 MiB | 294 MiB | 2.77 MiB | 3.87 MiB |
| 153 | 12.18 s | 1.26 s | 11.87 s | 2,886 MiB | 1,002 MiB | 4.79 MiB | 8.41 MiB |

Wall time includes command startup. Peak RSS comes from the operating system's command resource report. Disk figures are allocated blocks for the generated output and the local Krate directory after the edit. They exclude dependencies and source. The large case contained 736 output files and 877 files under the Krate cache. One build per condition establishes an actionable scaling signal, with no claim about a universal growth rate.

The 153-post rebuild was about **9.4 times slower than the unchanged build** and **16.3 times slower than the same edit on the three-post site**. A large edited document is unnecessary to trigger this cost.
