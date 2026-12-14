# orch-heap

Gives memory that a long-running program has freed back to the operating system. glibc keeps freed
pages in its arenas until asked; a program that reads and writes megabyte buffers on many threads
then stays several times larger than what it holds. `give_back_free_memory` is the one place that
asks (`malloc_trim`); it does nothing where there is no such call (not Linux, not glibc).
`keep_giving_back` runs it on a timer, one period for every program (`DEFAULT_PERIOD`).
