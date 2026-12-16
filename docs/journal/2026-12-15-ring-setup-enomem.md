# `io_uring_setup` ENOMEM in CI on Ubuntu 26.04

**Status:** OPEN. Cause identified. The CI change has not yet run on a GitHub
runner; it needs consecutive green runs of `Test (ubuntu-latest)` to close.

## Symptom

`Test (ubuntu-latest)` failed in a different test each time with
`io_uring_setup(2): Cannot allocate memory (os error 12) (ENOMEM)`. From
2026-11-17 to 2026-12-15 the job ran 46 times. Six runs failed with that
message: 45782048941, 49380269685, 49381336766, 49412226972, 49429817202 and
49515755612. Three more failed in tests that discarded the run's error, with
"only 0 connections were attempted" (49481922290, 49493666296) or "only 0
connections timed out" (45863249339). Those may have the same cause; the logs
cannot show it. Making ring setup fail on purpose (`ulimit -l 0`) produces both
messages, and both tests now print the run's error. `Test (release)` had no such failure in the 27 of its runs whose
logs were searched. Every searched log names the image `ubuntu-26.04`.

## Cause

A kernel bug. `io_region_allocate_pages` (`io_uring/memmap.c`) first asks for
one contiguous block. If there is none it calls `alloc_pages_bulk_node`, which
does not support memory cgroup accounting and returns a single page when
accounting is on. The function treats the short count as failure and returns
`ENOMEM`, however much memory is free. Mainline 68477e4c562e fixes it by
allocating the remaining pages one at a time. v7.4-rc1 has the fix. v6.17.13,
v7.2.12 and v7.3.8 do not. The stable 7.3 branch took it on 2026-12-14
(a9702959f6f9), and the 6.18 branch has it as well.

cachecannon runs ringline at its default ring sizes, 4096 submission and 65536
completion entries. The completion ring is then an order-9 allocation, a
contiguous 2 MiB, and the submission entries are order 6.

Measured in 16 GiB virtual machines. Free memory was split into single pages
that cannot be moved, and the remaining 2 MiB blocks were taken by the hugepage
pool, leaving about 1.6 GB free. Each kernel then did 100 ring setups at the
sizes above, with `RLIMIT_MEMLOCK` unlimited:

| Kernel | Has the fix | ENOMEM |
| --- | --- | --- |
| Ubuntu 26.04, 7.0.0-34 | no | 56 of 100 |
| mainline 7.3.4 | no | 55 of 100 |
| mainline 7.4.0-rc2 | yes | 0 of 100 |

The `kmem:mm_page_alloc` trace of one setup shows the order-9 allocation
failing on all three. On 7.0 and 7.3.4 the setup stops there. On 7.4-rc2 it goes
on to the submission entries and succeeds. With 16384 completion entries no
setup failed on any of the three.

7.3.4 was chosen as the fixed control and failed. The fix had been seen on the
tip of the stable branch, not in that release.

## Ruled out

- **`RLIMIT_MEMLOCK`.** ringline names the limit in its message when the limit
  is finite and the kernel charges rings to it. All six messages took the other
  branch. The setups in the table ran with no limit.
- **Too little memory, or too many rings at once.** Setup failed with 1.6 GB
  free and one ring open.
- **Pinning the job to `ubuntu-24.04`.** That runner's kernel was 6.17 when the
  comment in `ci.yml` was written, and v6.17.13 has the same code.

## Change

The job builds the tests, then drops the file cache and compacts memory, then
runs them. In a 16 GiB, 7.0 virtual machine running the suite on 4 CPUs:

| State | Free blocks, in 2 MiB units (two rounds) | Suite |
| --- | --- | --- |
| cache filled, before the suite | 26, 145 | |
| after that suite | 85, 144 | 338 passed, both |
| cache filled, then dropped and compacted | 4594, 6887 | |
| after that suite | 5194, 5920 | 338 passed, both |

The suite did not fail in either state, so the CI
failure itself was not reproduced, and the table shows only that the blocks a
ring needs are plentiful for the whole suite after the reset. Filling the file
cache, or leaving every other anonymous page free, did not produce `ENOMEM`
either: the kernel reclaimed or compacted enough. Compaction did not help when
the pages between the gaps could not be moved (50 of 100 still failed).

The job prints the kernel version and `/proc/buddyinfo` before the tests. The
last two columns are the free blocks of 2 MiB and 4 MiB.

`Test (release)` is unchanged because it has not failed.

## To close or reopen

- At the confirmed rate, 6 in 46, ten runs all pass by chance one time in four.
  22 consecutive passes are needed for 95% confidence.
- If `ENOMEM` comes back, read the printed `buddyinfo`. Many free blocks there
  mean the suite used them up or the cause is different. The next option is
  fewer completion entries (`ConfigBuilder::cq_entries`), which also changes
  production runs and has to be measured first.
- Remove the step once the runner's kernel has 68477e4c562e.
- Users on an affected kernel can hit the same error in a benchmark run.
  ringline could retry with a smaller completion ring.
