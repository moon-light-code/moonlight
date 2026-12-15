# Warm synthetic submission benchmark

`warm_submit.rs` is a standalone CPU microbenchmark for 5,000 and 10,000
synthetic draws. Its submit phase imports the **same `plan_group_actions` source**
that `Host::send_groups` uses to choose `ExecuteCommandLists` slices and fence
actions. No Cargo dependency, build script, game binary, launcher, game DLL,
shader, or GPU is loaded. The compiler and executable use normal operating system
libraries.

The input is warm by construction: each draw already has a resolved pipeline ID
and fixed resource IDs. Draw `i` reads the resource written by draw `i-1` (draw
0 wraps to the last); the second read and each write are deterministic. Each run checks the complete
ordered draw record, including pipeline and resource uses, against the reference.
A negative control swaps two draws and confirms that the check catches it.

From the repository root, with an existing trusted Rust compiler and linker, compile
and run `rustc --edition=2024 --test bench/warm_submit.rs -o bench/warm_submit_tests.exe`,
then `rustc --edition=2024 -O bench/warm_submit.rs -o bench/warm_submit.exe`.
On an MSVC host, configure the existing SDK libraries and pass `-C linker=<path>`.
Set `TMP` and `TEMP` to a directory inside this checkout before compiling.

With the buffers preallocated and warmed, the printed medians and 95th
percentiles measure CPU copying of resolved records (`prepare`) and the
production group action planner plus a mock queue append and signal count
(`submission`). The timed plan repeats one boundary, so the
`ReusePreviousMark` arm runs and the group signal count is printed with the
timings (the production tail sends one more signal that this mock does not
time).
GPU wait is explicitly unavailable. The harness excludes draw recording,
`State::bind`, descriptor lookup, pipeline creation, D3D12 calls, driver
overhead, actual GPU execution, and real fence synchronization. Its numbers
cannot establish a frame rate or the effect of any production optimization on
the game. They only bound this small planning seam under the stated synthetic
input; the output is evidence for the run that produced it, not a committed
result.
