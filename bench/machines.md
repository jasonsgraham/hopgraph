# Benchmark machines

The machines that measure HopGraph against [Performance Targets](../PLAN.md#performance-targets) (M0-06, [#6](https://github.com/jasonsgraham/hopgraph/issues/6)). HopGraph itself is always measured on a 16 GB reference machine; the secondary machine only runs baselines that need more memory.

**Current plan (Dec 2026)**: no hardware is bought or rented until HopGraph has a working database. Until then `ref-mac` is the only reference machine: all development, testing, and measurement happen there, with the datasets on an external drive. M0 work that needs `ref-linux` or `secondary` (Linux hardware counters, the self-hosted regression gate, 64 GB baselines) waits for them, and results from `ref-mac` are labelled as such. Linux-specific M0 studies run on the borrowed `pop-os`, whose results answer Linux questions (relative I/O modes, kernel behavior) but are not reference numbers.

| ID | Role | Status | Hardware | OS |
| :--- | :--- | :--- | :--- | :--- |
| `ref-linux` | Primary reference: performance targets, hardware counters, the CI regression gate (M0-18) | Deferred | x86-64, 8 Zen 4 cores, 16 GB, NVMe (spec below) | Ubuntu 24.04 LTS |
| `ref-mac` | macOS reference: targets on typical data-science hardware | In service | MacBook Pro Mac14,7, Apple M2 (4 performance + 4 efficiency cores), 16 GB, 1 TB internal SSD ([`ref-mac.json`](machines/ref-mac.json)) | macOS 26.7.1 (25G241) |
| `pop-os` | Borrowed Linux machine for M0 studies (M0-36's Linux half); not a reference | In service, studies only | MacBook Pro 9,2 (2012): Intel Core i5-3210M (2 cores, 4 threads), 16 GB, SATA SSD ([`pop-os.json`](machines/pop-os.json)) | Pop!_OS 24.04 LTS, kernel 6.18 |
| `secondary` | Baselines that need 64 GB: NetworKit, GAPBS, and GDS on graphs that don't fit in 16 GB (M0-31, M0-33) | Deferred | Hetzner AX42: AMD Ryzen 7 PRO 8700GE (8 Zen 4 cores), 64 GB DDR5 ECC, 2 × 512 GB NVMe | Ubuntu 24.04 LTS |

Each machine's exact specification is its fingerprint, committed as `bench/machines/<id>.json` when the machine enters service and re-recorded when hardware, OS, or firmware changes. The harness (M0-15) stores a full fingerprint, including the current state, with every result.

```console
$ bench/machines/machine fingerprint    # JSON: stable specs + current state
$ bench/machines/machine check          # hygiene rules; exits 1 and prints the fix for each failure
```

## Specifications

### `ref-linux`: buy

- **CPU**: 8 physical x86-64 cores of one type, AMD Zen 4 (e.g. Ryzen 7 8845HS or 7840HS in a mini PC). Hybrid Intel parts are out: P/E scheduling adds variance the harness can't control. Zen 4 matches the secondary machine, so the "≤ 2× NetworKit on the secondary machine" targets compare the same microarchitecture.
- **Memory**: exactly 16 GB, dual channel (2 × 8 GB DDR5 or soldered LPDDR5). The 16 GB limit must be physical, not only a cgroup cap: page cache and memory bandwidth behave differently on a 64 GB machine with a 16 GB cap.
- **Storage**: a 2 TB NVMe PCIe 4.0 drive for `/data` (the `full` dataset tier needs about 290 GB, plus bundles and spill files), separate from the OS drive if the chassis has two slots.
- **OS**: Ubuntu 24.04 LTS, GA kernel, no desktop environment.

### `secondary`: rent

A Hetzner AX42 dedicated server (about €97/month plus setup, Nov 2026), rented only for baseline campaigns. It is bare metal, so hardware counters work and no neighbours share the CPU. Use 8 physical cores, not 8 vCPUs: on most clouds 8 vCPUs are 4 cores with SMT, which would handicap the baselines and flatter HopGraph's ratios. If a cloud VM is used instead, it must have 8 physical cores (16 vCPUs, e.g. AWS `m6id.4xlarge` with local NVMe), and its instance type goes into the fingerprint. The two NVMe drives form a RAID 0 volume mounted at `/data`.

### `ref-mac`: this development Mac

`HOPGRAPH_DATA` points at an external drive (a 4 TB Toshiba USB 3 disk, exFAT) for the `full` dataset tier. The fingerprint records the data volume's device and bus protocol (`storage` in `machine fingerprint`), because the drive bounds cold-cache and spill numbers. The disk reads about 87 MB/s cold (`20261213T031454Z-scan-wc-livejournal-cold`). After sustained writes (about 15 GB of CSR builds in Dec 2026) it slowed to 1–3 MB/s for over an hour, behaviour typical of a shingled (SMR) disk. Bundles, spill files, and other write-heavy work therefore go on the internal SSD (`HOPGRAPH_DATA=bench/data`, about 100 GB free), and the external drive holds the downloaded tier. Its 4 + 4 core split means 8-thread results are not comparable to `ref-linux`; targets are reported per machine.

## Hygiene

`machine check` enforces these rules before every measured run. The harness refuses to record a result from a failing machine.

| Rule | Linux | macOS | Windows |
| :--- | :--- | :--- | :--- |
| Idle | 1-minute load average ≤ 1.0 | CPU busy ≤ one core's worth (100 / cores %, 12.5% on 8 cores) over a 3-second sample: the load average stays near 2 on an idle Apple Silicon Mac | As macOS, from `GetSystemTimes` |
| Enough free space in the data directory (`--need-gb`) | ✓ | ✓ | ✓ |
| CPU governor `performance` on every core | ✓ | No control exposed | Power plan High or Ultimate Performance |
| Turbo/boost **on** for the `acceptance` profile, **off** for the `gate` profile | ✓ | No control exposed | Not enforced |
| Swap off, so memory-limit runs fail instead of paging to swap | ✓ | Not enforced: macOS always has dynamic swap; peak RSS is the measured limit | No page file |
| `perf_event_paranoid` ≤ 1, for hardware counters | ✓ | Not needed: counters come from `proc_pid_rusage` ([harness.md](harness.md#measurements)) | n/a: no counters ([harness.md](harness.md#measurements)) |
| On AC power | ✓ (if a battery exists) | ✓ | ✓ |
| Low Power Mode off, no thermal or performance warning | n/a | ✓ | n/a |
| Spotlight indexing off for the data volume | n/a | ✓ | Windows Search service stopped |
| Antivirus skips the data directory, so first reads aren't scanned | n/a | n/a | Defender real-time scanning off or the data dir excluded (checkable only from an elevated session) |
| Elevated session, for cold runs | n/a | n/a | ✓ |

**Profiles.** `acceptance` measures performance targets the way users run: turbo on, governor `performance`. `gate` is for the regression gate (M0-18), which compares instruction counts and wall time against `main`: turbo off for the lowest run-to-run noise. The gate runs only on `ref-linux`, because macOS exposes no frequency control.

**Cold and warm cache.** Cold-cache runs drop the page cache first: `sync; echo 3 | sudo tee /proc/sys/vm/drop_caches` on Linux, `sync; sudo purge` on macOS. On Windows the harness empties every working set and the system file cache, writes modified pages back, and purges the standby list (what RAMMap's Empty menu does), which needs an elevated session. The harness (M0-15) does this; the machine must allow it without a password prompt (see setup). Windows has no query for which pages of a file are cached, so there, unlike on Linux and macOS, the harness can't verify the cache state it set up.

## Setup

### Linux (`ref-linux`, `secondary`)

```console
# packages: perf for hardware counters, cpupower for the governor
$ sudo apt install linux-tools-generic linux-tools-$(uname -r) build-essential git python3-venv zstd
# governor and counters, persistent across reboots
$ printf '[Unit]\nDescription=CPU governor performance\n[Service]\nType=oneshot\nExecStart=/usr/bin/cpupower frequency-set -g performance\n[Install]\nWantedBy=multi-user.target\n' | sudo tee /etc/systemd/system/cpu-performance.service
$ sudo systemctl enable --now cpu-performance.service
$ echo 'kernel.perf_event_paranoid = 1' | sudo tee /etc/sysctl.d/90-hopgraph-bench.conf
# swap off
$ sudo swapoff -a && sudo sed -i '/\sswap\s/d' /etc/fstab
# no background work during runs
$ sudo systemctl disable --now unattended-upgrades.service apt-daily.timer apt-daily-upgrade.timer
# passwordless cache drop and frequency control for the benchmark user
$ echo "$USER ALL=(root) NOPASSWD: /usr/bin/tee /proc/sys/vm/drop_caches, /usr/bin/cpupower" | sudo tee /etc/sudoers.d/hopgraph-bench
# data directory
$ sudo mkdir -p /data/hopgraph && sudo chown "$USER" /data/hopgraph && export HOPGRAPH_DATA=/data/hopgraph
```

### macOS (`ref-mac`)

```console
$ sudo mdutil -i off /                       # the system volume
$ sudo mdutil -i off /Volumes/<data volume>  # the volume that holds HOPGRAPH_DATA
$ sudo pmset -a lowpowermode 0
$ echo "$USER ALL=(root) NOPASSWD: /usr/sbin/purge" | sudo tee /etc/sudoers.d/hopgraph-bench
```

Turn off Apple Intelligence (System Settings → Apple Intelligence & Siri). Photos' media analysis has no setting, so stop it for the duration of a benchmark session with `launchctl disable gui/$(id -u)/com.apple.mediaanalysisd && launchctl kill TERM gui/$(id -u)/com.apple.mediaanalysisd`, and afterwards run `launchctl enable gui/$(id -u)/com.apple.mediaanalysisd`. Otherwise `spotlightknowledged`, `knowledgeconstructiond`, and `mediaanalysisd` keep two or three cores busy for hours after a reboot or a large file cleanup, and `machine check` fails the idle rule. This was observed on `ref-mac` in Dec 2026, with `mediaanalysisd` alone at 220% CPU in bursts.

Keep the lid open on AC power, quit other applications, and pause Time Machine during runs.

### Windows (#28)

No Windows machine is in service yet ([#6](https://github.com/jasonsgraham/hopgraph/issues/6)). The harness and the CSR spike run on Windows 11, and CI runs both on GitHub's Windows runners. A machine needs Git for Windows, the Visual Studio Build Tools (MSVC), rustup, Python 3.12, and Tailscale. From an elevated PowerShell:

```console
> Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0; Set-Service sshd -StartupType Automatic; Start-Service sshd
> New-ItemProperty HKLM:\SOFTWARE\OpenSSH -Name DefaultShell -Value 'C:\Program Files\Git\bin\bash.exe' -Force
> powercfg /setactive SCHEME_MIN                                   # High performance
> Stop-Service WSearch; Set-Service WSearch -StartupType Disabled  # no indexing
> Add-MpPreference -ExclusionPath D:\hopgraph-data                 # the data directory; and the repository
> bcdedit /set "{current}" truncatememory 0x400000000              # only if the machine has more than 16 GiB
```

Then turn the page file off (System Properties → Advanced → Performance → Virtual memory → No paging file), pause Windows Update for the session, and restart. Authorize the benchmark key for the administrator account in `C:\ProgramData\ssh\administrators_authorized_keys`: an administrator's SSH session is elevated, which cold runs need. The data directory must be on the internal NVMe drive. Copy built inputs (the CSR builds, `node_feat.f32`) there instead of rebuilding them.

## Reachability

The harness reaches each machine by an SSH host alias equal to its ID (`ssh ref-linux`, `ssh secondary`; `ref-mac` runs locally). `ref-linux` is also a GitHub Actions self-hosted runner with the label `hopgraph-reference`; the nightly workflow (`.github/workflows/bench.yml`) and the regression gate (M0-18) start only after the repository variable `BENCH_RUNNER_READY` is `true`.

Bringing a machine into service:

1. Apply the setup above, then run `bench/machines/machine check` until it passes.
2. Commit its fingerprint: `bench/machines/machine fingerprint` → `bench/machines/<id>.json` (the `stable` section, as in `ref-mac.json`).
3. Fetch and verify the datasets: `bench/datasets/fetch --tier full` ([datasets README](datasets/README.md)). On the first machine this pins the checksums of the large files.
4. `ref-linux` only: register the self-hosted runner (Settings → Actions → Runners) with the label `hopgraph-reference`, then set `BENCH_RUNNER_READY` to `true`.
5. Update the status column above.
