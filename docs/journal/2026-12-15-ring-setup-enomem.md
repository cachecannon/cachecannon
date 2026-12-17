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
messages, and both tests now print the run's error. `Test (release)` had no such
failure in the 27 of its runs whose logs were searched. Every searched log names
the image `ubuntu-26.04`.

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
completion entries, and ringline sets `IORING_SETUP_SQE128 |
IORING_SETUP_CQE32`. The ring region (header, 32-byte CQEs and the SQ index
array) is then 517 pages, more than the 512 of an order-9 block, so it is an
order-10 allocation, a contiguous 4 MiB. The array of 128-byte SQEs is 128
pages, order 7 (512 KiB).

Measured in 16 GiB virtual machines. Free memory was split into single pages
that cannot be moved, and the remaining 2 MiB blocks were taken by the hugepage
pool, leaving about 1.6 GB free. Each kernel then did 100 ring setups with 4096
submission and 65536 completion entries and `RLIMIT_MEMLOCK` unlimited.

The reproducer set neither `SQE128` nor `CQE32`. With its 64-byte SQEs and
16-byte CQEs the ring region is order 9 (2 MiB) and the SQE array order 6, one
order below ringline's in each. A failed allocation takes the same
`io_region_allocate_pages` fallback at either order. ringline's own ring was not
set up under this fragmentation.

| Kernel | Has the fix | ENOMEM |
| --- | --- | --- |
| Ubuntu 26.04, 7.0.0-34 | no | 56 of 100 |
| mainline 7.3.4 | no | 55 of 100 |
| mainline 7.4.0-rc2 | yes | 0 of 100 |

The `kmem:mm_page_alloc` trace of one setup shows the order-9 allocation
failing on all three. On 7.0 and 7.3.4 the setup stops there. On 7.4-rc2 it goes
on to the submission entries and succeeds. With 16384 completion entries no
setup failed on any of the three. That was at the reproducer's entry sizes,
where the ring region is then order 7. With `CQE32`, 32768 entries fit in an
order-9 block (2 MiB) and 16384 in an order-8 block (1 MiB); neither was
measured.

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

| State | Free 4 MiB (order-10) blocks (two rounds) | Suite |
| --- | --- | --- |
| cache filled, before the suite | 26, 62 | |
| after that suite | 41, 61 | 338 passed, both |
| cache filled, then dropped and compacted | 2708, 3303 | |
| after that suite | 2812, 2836 | 338 passed, both |

The counts are the last column of `/proc/buddyinfo`, summed over zones. The
suite did not fail in either state, so the CI failure itself was not reproduced.
The table shows only that the blocks ringline's ring needs are far more numerous
after the reset, before and after the suite. Filling the file cache, or leaving
every other anonymous page free, did not produce `ENOMEM` either: the kernel
reclaimed or compacted enough. Compaction did not help when the pages between
the gaps could not be moved (50 of 100 still failed).

The job prints the kernel version and `/proc/buddyinfo` before the tests. The
last column (order 10, 4 MiB) is what ringline's default ring needs. A free
order-9 block, in the column before it, is too small.

`Test (release)` is unchanged because it has not failed.

## To close or reopen

- At the confirmed rate, 6 in 46, ten runs all pass by chance one time in four.
  22 consecutive passes are needed for 95% confidence.
- If `ENOMEM` comes back, read the last column of the printed `buddyinfo`. Many
  free blocks there mean the suite used them up or the cause is different. The
  next option is fewer completion entries (`ConfigBuilder::cq_entries`), which
  also changes production runs and has to be measured first.
- Remove the step once the runner's kernel has 68477e4c562e.
- Users on an affected kernel can hit the same error in a benchmark run.
  ringline could retry with a smaller completion ring.
