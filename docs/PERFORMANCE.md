# Performance (M6)

Live system metrics read by the daemon from the kernel's own interfaces, and system traces
recorded by the platform's **Perfetto**. Rhizome implements no tracing of its own.

| Operation | Kind | Body → result |
|---|---|---|
| `perf.snapshot` | request/response | `PerfSnapshotRequest{window_ms, top_processes}` (or no body) → `PerfSnapshot` |
| `perf.stream` | download (live) | `PerfStreamRequest{interval_ms, count, top_processes}` (or no body) → `PerfStreamInfo{interval_ms, count}` + length-delimited `PerfSnapshot`s |
| `perf.trace` | download (file) | `PerfTraceRequest{duration_ms, preset, config, buffer_kb}` (or no body) → `PerfTraceInfo{size, duration_ms, preset, perfetto_version, note}` + the trace file |

All three need the capability **`performance`** (standard, not dangerous: read-only
measurements). The daemon detects it when it runs as root (backend `procfs`; `requires root`
otherwise). An empty capability request gets it; apps need the user's grant. Code:
`android/daemon/src/perf/` (pure parsers in `parse.rs`, the sampler in `sample.rs`, Perfetto in
`trace.rs`), shared limits and stream framing in `crates/core/src/perf.rs`, CLI in
`crates/cli/src/perf.rs`, manager card in `android/apps/manager/.../PerfCard.java`.

## Metrics and sources

Rates (CPU %, bytes/s, busy %) need two samples: `perf.snapshot` reads the counters, sleeps
`window_ms`, reads them again; `perf.stream` reports each sample relative to the previous one.
Everything else is read once at the end of the window. No shelling out.

| Field | Source | Units / notes |
|---|---|---|
| `cpu.usage_percent`, `user/system/iowait/irq_percent` | `/proc/stat` aggregate `cpu` line | share of all jiffies in the window; busy = total − idle − iowait; user includes nice; irq = irq + softirq |
| `cpu.cores[]` | `/proc/stat` `cpuN` lines; `/sys/devices/system/cpu/possible`, `cpuN/online` | one entry per possible core; an offline core (no `cpuN` line, or `online` = 0) reports `online=false`, usage 0 |
| `cores[].freq_khz/min_khz/max_khz/governor` | `cpuN/cpufreq/scaling_{cur,min,max}_freq`, `scaling_governor` (falls back to the core's `cpufreq/policyN/` when `cpuN/cpufreq` is missing) | kHz; current frequency 0 for offline cores |
| `cores[].cluster` | `cpufreq/policyN/related_cpus` (or `affected_cpus`) | N, the policy index (e.g. 0 / 4 / 7 on a Pixel) |
| `load1/5/15`, `running`, `total_tasks` | `/proc/loadavg` | |
| `memory.*_kb` | `/proc/meminfo` (`MemTotal`, `MemAvailable`, `MemFree`, `Cached`, `Buffers`, `SwapTotal`, `SwapFree`, `Shmem`, `Slab`) | KiB |
| `memory.zram_used_kb` | `/sys/block/zram*/mm_stat`, 2nd field (compressed data size), summed | KiB; 0 = no zram |
| `memory.psi_some_avg10`, `psi_full_avg10` | `/proc/pressure/memory` | % of time stalled over 10 s; −1 = not available (kernel without PSI) |
| `gpu` | Adreno: `/sys/class/kgsl/kgsl-3d0/{gpuclk, max_gpuclk, gpu_busy_percentage or gpubusy, gpu_model}`; Mali: `/sys/devices/platform/*mali*/{cur_freq, max_freq, utilization}` (or its `devfreq/*`); otherwise the first `/sys/class/devfreq/*` whose name contains gpu/mali/kgsl (`cur_freq`, `max_freq`, `load`) | best effort; MHz (Hz/kHz/MHz are told apart by magnitude); `source` = `kgsl`, `mali` or `devfreq:<dev>`; all empty when nothing is found |
| `disks[]` | `/proc/diskstats` | bytes/s = Δsectors × 512 / window; busy % = Δio_ticks / window (capped at 100). Reported: whole devices that did I/O in the window (partitions are skipped, they double-count their disk) plus the device holding `/data` (matched by major:minor from mountinfo) even when idle; loop and RAM disks only when busy |
| `network[]` | `/sys/class/net/*/statistics/{rx,tx}_bytes` | interfaces that are up (`operstate` up, or unknown with IFF_UP, as `diag.network`); bytes/s; an interface that appeared during the window starts at 0 |
| `power` | the battery under `/sys/class/power_supply` through the diagnostics `sysfs` source | `current_ua` uses the same sign normalisation as `diag.battery` (**positive = charging**, the sign is flipped when the driver contradicts the reported status); `power_mw` = V × I (positive = into the battery) |
| `thermal[]` | `/sys/class/thermal/thermal_zone*/{type,temp}` through the same source as `diag.thermal` | m°C, with the kind guessed from the name |
| `top[]` | `/proc/<pid>/stat` utime+stime deltas, `status` (uid), `cmdline` (argv[0], since `comm` is cut at 15 bytes), `/data/system/packages.list` | `cpu_percent` = share of **one core** (can exceed 100 for multi-threaded processes); `rss_kb` from stat; `package` only when the uid maps to exactly one package. Processes that appeared or whose pid was recycled during the window are skipped. Read only when `top_processes` > 0 |

`timestamp_ms` is CLOCK_REALTIME at the end of the window; `window_ms` the window actually
measured.

## Limits (clamped, not refused)

| Field | 0 means | Range |
|---|---|---|
| `PerfSnapshotRequest.window_ms` | 250 ms | 50 – 5000 ms |
| `top_processes` (both requests) | none | at most 50 |
| `PerfStreamRequest.interval_ms` | 1000 ms | 100 – 60 000 ms |
| `PerfStreamRequest.count` | 60 | 1 – 3600 |
| `PerfTraceRequest.duration_ms` | 10 000 ms | 1000 – 120 000 ms |
| `PerfTraceRequest.buffer_kb` | 32 768 (32 MiB) | 1024 – 262 144 (256 MiB) |

The effective values come back in `PerfSnapshot.window_ms`, `PerfStreamInfo` and
`PerfTraceInfo.duration_ms`. An unknown `preset` is `INVALID_REQUEST`.

## The stream format (`perf.stream`)

A download whose bytes are a sequence of **length-delimited `PerfSnapshot` messages**: each is a
protobuf varint length followed by that many bytes (protobuf's `writeDelimitedTo`, prost's
`encode_length_delimited`). The first sample comes one interval after the request (it is
relative to a baseline read when the request arrives), then one per interval, `count` in all.

It is a **live download** (`Download::live`, see [PROTOCOL, Streaming](PROTOCOL.md#streaming-a4)):
each sample is sent as its own `StreamChunk` as soon as it is taken, instead of filling 1 MiB
chunks; the stream ends with an empty `last` chunk. Receivers must not assume one snapshot per
chunk (decode across chunk boundaries; `core::perf::DelimitedDecoder` does this, and
`Client::perf_stream` calls back once per snapshot).

On the daemon the source is a `Read` adapter (`perf::SampleStream`) that sleeps until the next
sample is due, reads the counters, encodes the snapshot and returns it. The connection thread
is therefore busy for at most `count × interval` plus slack: the adapter also ends at a deadline
of `count × interval + 10 s`, and after a stall (slow client) it restarts the cadence instead of
bursting. When the client goes away the next write fails, the session ends and drops the
adapter, so sampling stops at once. A client that keeps the connection open but stops reading
is bounded by the socket's send timeout (300 s, the same as the idle read timeout). The client
cancels by closing the connection (there is no in-band cancel).

## Perfetto (`perf.trace`)

The daemon runs the platform's own `/system/bin/perfetto` (the client of the `traced` service,
present since Android 9) as

```
perfetto --txt -c - -o <file>
```

with a text-format TraceConfig on stdin, waits for it, then streams the file: `PerfTraceInfo{size,
duration_ms, preset, perfetto_version, note}` followed by exactly `size` bytes. Open the file at
<https://ui.perfetto.dev>. No `perfetto` binary → `CAPABILITY_UNAVAILABLE`. A trace is recorded
before the metadata is sent, so the request blocks for the duration (clients need a read
timeout above `duration + 15 s`; the CLI uses duration + 75 s).

- **Duration and buffer** are chosen by the daemon (limits above). perfetto is killed if it is
  still running 15 s after the duration (`TIMEOUT`).
- **One trace at a time** per daemon; a second request while one is recording or streaming gets
  `DAEMON_UNAVAILABLE` ("another trace is being recorded"), retry later.
- **Where the file lives.** `<state>/tmp/trace-<random>.pftrace` (directory created with mode
  0700, owned by the daemon) when the daemon has a state directory. The daemon runs in the root
  provider's domain (KernelSU: `u:r:su:s0`, which its policy allows everything; Magisk: `magisk`),
  and perfetto exec'd from it stays in that domain (platform policy only transitions `shell` and
  a few system domains into `perfetto`), so perfetto can create the file there and connect to
  `traced`'s consumer socket. If perfetto fails within 5 s without producing the file (a policy
  that denies the directory), the recording is retried once in `/data/misc/perfetto-traces/`,
  the directory platform policy always lets perfetto write. The file is opened without
  following symlinks and **unlinked before streaming**, so it is gone however the stream ends
  (done, error, client gone); on failure it is deleted too.
- **perfetto errors** (traced not running, a config it rejects, ...) come back as `INTERNAL` with
  the last part of perfetto's stderr.

### Presets

| Preset | Records |
|---|---|
| `default` | `linux.ftrace` sched_switch, sched_wakeup(_new), process exit/free, task newtask/rename, cpu_frequency, cpu_idle, suspend_resume (+ `compact_sched` on Android 11+); `linux.process_stats` (process names, 1 s polling); `linux.sys_stats` meminfo + vmstat every 1 s |
| `cpu` | the default sched/frequency events plus sched_waking, sched_blocked_reason, irq entry/exit; process stats; `linux.sys_stats` stat counters (CPU times, forks) every 1 s |
| `memory` | counters only, no heap profiling: ftrace kmem/rss_stat, mm_event, lowmemorykiller, oom_score_adj_update, mark_victim; process stats (RSS per process, 1 s); meminfo + vmstat every 1 s |
| `power` | `android.power` battery counters (capacity, charge, current; 1 s) and power rails when the device has them; ftrace cpu_frequency, cpu_idle, suspend_resume, gpu_frequency, clock_set_rate, sched_switch; process stats |

All presets use one ring buffer of `buffer_kb`. Events a kernel lacks are skipped by traced.

### Custom configs

`PerfTraceRequest.config` (CLI `--config file.pbtxt`) is a text-format TraceConfig passed
through after checks, because `performance` is not a dangerous capability:

- Its **duration is capped**: every top-level `duration_ms` is removed and one is appended:
  the config's own value if it is smaller than the request's `duration_ms` (default 10 s, max
  120 s), otherwise the request's. A config without `duration_ms` gets the request's.
- Only these **top-level fields**: `buffers`, `data_sources`, `duration_ms`,
  `builtin_data_sources`, `write_into_file`, `file_write_period_ms`, `max_file_size_bytes`,
  `flush_period_ms`, `flush_timeout_ms`, `data_source_stop_timeout_ms`,
  `incremental_state_config`, `unique_session_name`, `compression_type`,
  `enable_extra_guardrails`, `lockdown_mode`, `prefer_suspend_clock_for_duration`,
  `trace_filter`, `statsd_logging`, `notify_traceur`, `allow_user_build_tracing`,
  `bugreport_score`. Triggers, deferred or delayed starts, `output_path` and report uploads are
  refused (they would change when the trace stops or where the data goes).
- Only these **data sources**: `linux.ftrace`, `linux.process_stats`, `linux.sys_stats`,
  `linux.system_info`, `android.power`, `android.gpu.memory`,
  `android.surfaceflinger.frametimeline`, `gpu.counters`, `gpu.renderstages`. Sources that capture
  content (logcat, input events, network packets, heap dumps, perf call stacks, the package list)
  are refused.
- The `buffers` must total at most 256 MiB; at most 64 KiB of config; at least one data source.
- Lists of messages (`field: [{...}]`) are not accepted; repeat the field instead.

A refused config is `INVALID_REQUEST` with the reason. Presets pass the same checks.

## CLI

```
rhizome perf [--top N] [--json]                  one snapshot over 500 ms (top 10 processes)
rhizome perf watch [--interval 1s] [--count N]   live view (perf.stream), redrawn in place on a TTY;
                                                 --json prints one JSON object per line
rhizome perf trace [--duration 10s] [--preset default|cpu|memory|power]
                   [--config file.pbtxt] [--buffer-mb 32] [-o out.perfetto-trace] [--force]
```

`watch --count 0` (the default) runs until Ctrl-C, chaining streams of 3600 samples. `trace`
refuses to overwrite an existing file without `--force`, shows a progress line on a TTY
(recording, then downloading), writes `<file>.rhizome-part` and renames it when complete, and
prints `Open it at https://ui.perfetto.dev`. The default file name is
`rhizome-<UTC time>.perfetto-trace`. Against a daemon without M6 the CLI says to update the
module.

## Manager

The Device tab starts with a **Performance** card (no sixth tab, so the bottom bar stays usable
on narrow screens): CPU %, per-core mini bars (green / amber ≥ 50 % / red ≥ 85 %, grey =
offline), memory, power, GPU and the five busiest processes (app labels for packages). It calls
`perf.snapshot` (500 ms window, top 5) about every 2 s **only while the Device tab is on screen
and the activity is resumed**. An older daemon (`UNSUPPORTED_OPERATION`) shows "update the
module" and polling stops; so does a refused capability. The manager requests `performance`.
Device › Performance has the live view (`perf.stream`) and Perfetto recording (`perf.trace`):
preset or a custom TraceConfig text file (at most 64 KiB, like `--config`), duration, and the
buffer size (like `--buffer-mb`).
