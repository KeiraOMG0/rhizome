# Ultimate Root — Ecosystem Architecture Task

**Type:** architecture planning and repository analysis. **No implementation.**
**Deliverable:** `docs/ULTIMATE_ROOT_ECOSYSTEM_PROPOSAL.md`, plus the 10-point summary in [Deliverable](#deliverable). Then **stop and wait for approval.**

Ultimate Root is a proposed companion to ADB Ultimate. It covers advanced administration that needs root or other high privilege. The two projects must form **one ecosystem**: no duplicated execution engines, protocols, device info, logging, authorization, or APIs.

---

## Hard rules

### Never
- Begin implementing Ultimate Root
- Refactor ADB Ultimate, or change its code to fit this proposal
- Interrupt or derail M3
- Invent repository functionality that doesn't exist
- Assume undocumented Android, KernelSU, or Magisk behavior
- Treat root, Shizuku, and ADB as interchangeable
- Treat root as permission to perform any operation
- Give third-party plugins root just because the host app has it
- Invent kernel or system tunables, or assume they work across devices
- Add abstraction for its own sake, or overengineer
- Propose monolithic designs or duplicate existing functionality
- Claim a feature works without evidence

### Always
- Treat **source code, commits, and tests as authoritative**. `adb_ultimate.md` and the other docs may be out of date.
- Label every claim as **[verified]** (with its source: repo file, upstream source, official docs) or **[assumption]**
- Verify uncertain technical claims against current upstream docs and source
- Prefer small, modular designs and least privilege
- Explain any major architectural improvement you find; don't silently apply it

---

## Step 1 — Inspect before proposing

1. Map the whole relevant repository structure
2. Read `adb_ultimate.md` (formerly `CLAUDE.md`: architecture, rules, milestones, security)
3. Read `docs/` (ARCHITECTURE, PROTOCOL, CAPABILITIES, SECURITY, etc.)
4. Inspect the **M2 implementation** (package management, stated as complete) and the **start of M3** (process management, in progress)
5. Read `git log` to establish the real current state
6. Write down what actually exists: crates, protocol messages, capability definitions, backends, root provider abstraction, daemon lifecycle, module packaging, tests
7. List existing interfaces and abstractions that could be reused
8. List technical debt and architectural concerns relevant to this proposal
9. Research current Android, KernelSU, and Magisk behavior wherever it's uncertain

**Stated status (verify it):** M2 done, M3 starting.

---

## Step 2 — Questions the proposal must answer

### 2.1 Project boundaries
This is the starting division. Test it and suggest better boundaries where they're justified.

| ADB Ultimate (foundation) | Ultimate Root (companion) |
|---|---|
| Device connectivity, ADB integration | Advanced, root-aware filesystem admin |
| Device administration, structured ops | Advanced package management |
| Capability detection | System configuration |
| Execution backends, Shizuku (later) | Kernel interfaces and tunables (where supported) |
| Protocol and RPC | Advanced process administration |
| Shared device information | System diagnostics |
| CLI and future UI | Backup and restore |
| Common permission and authorization infrastructure | Mount inspection and management |
| | Advanced networking and sysadmin |
| | Root-provider integrations, root plugins and extensions |

Key question: many of these areas overlap with ADB Ultimate's own milestones (packages = M2, processes = M3, fs = M4, diagnostics = M5). Is the split between the projects **by feature domain** or **by privilege level within a domain**? Justify the answer.

### 2.2 Shared core
Candidates to share: capability engine · operation abstraction · execution engine · backend selection and routing · authorization · structured errors · request IDs · logging and audit · device info · protocol definitions · version compatibility · plugin API · config management.

Evaluate each form the shared core could take:
- a Rust workspace crate or library
- a shared protocol and SDK
- a shared on-device daemon
- multiple independently deployable components
- a combination

For each component, decide whether it is **shared** or **isolated**, and justify the decision.

### 2.3 Unified operation abstraction
- A feature requests an operation through one interface. It does not implement each backend itself.
- The engine picks a backend based on runtime capabilities, policy, authorization, and the operation's requirements.
- **Least privilege by default.**
- Backends to model: Android framework APIs · stock ADB/shell · Shizuku · root via KernelSU · root via Magisk · other root providers (only if technically justified) · exposed kernel interfaces.
- Model each backend's real capabilities, security boundaries, permissions, APIs, and limits accurately.
- The system must be able to explain: why an operation is unavailable, which backend was used, which capability is required, and what the limits are.

### 2.4 Root provider architecture
Fit into ADB Ultimate's **existing** root provider abstraction. Don't replace or duplicate it. Cover:
KernelSU vs Magisk differences · provider detection · runtime capability detection · SELinux domains and policy · daemon lifecycle · systemless install · module packaging · provider-specific extensions (kept out of the common API).

**Question:** should Ultimate Root ship its own module or daemon, or extend ADB Ultimate's? Consider two root daemons running at once, and two modules both trying to manage the same process.

### 2.5 Feature domains (design the modular structure; do not build)

| Domain | Scope |
|---|---|
| Filesystem | root browsing, metadata, ownership and mode, SELinux contexts, mounts, symlinks, editing, transfer, search, diff, fs diagnostics, systemless modification workflows |
| Packages | info, install/uninstall, enable/disable, freeze/unfreeze, permissions, appops, UID↔package mapping, APK and split-APK handling, app backup and restore |
| Processes | enumeration, details, trees, CPU/mem, UID mapping, threads, monitoring, capability-gated control |
| System config | supported tunables, display, refresh rate, animation scales, power/perf, VM tunables, networking (**only where discovered and supported**) |
| Kernel | `/proc`, `/sys`, kernel info, runtime tunables, device-specific interfaces, diagnostics. Each one **discovered, validated, and capability-gated.** |
| Diagnostics | system/build info, security state, SELinux, verified boot, mounts, services, storage, battery, thermal, display, network, kernel |
| Backup | app, APK, config, and file backup. Versioned, with manifests, checksums, restore preview, verification, rollback where practical. **Separate clearly:** what root can back up, what needs extra conditions (e.g. FBE/CE storage locked before first unlock, keystore-bound data, hardware-backed keys), and what can't be reliably backed up. |
| Networking | interfaces, routes, DNS, sockets, stats, firewall, diagnostics. Scoped to legitimate admin use; nothing silently destructive. |
| Automation | triggers, conditions, actions, scheduling, event-driven rules. Every action respects authorization, policy, and safety limits. |
| Plugins | manifests, SDK, versioning, compatibility, permissions, capability declarations, isolation, signing, distribution, API stability, revocation. Plugins work across both projects when their declared capabilities are available. |

Prefer structured interfaces over parsing human-readable output.

### 2.6 Security model (shared across both projects)
Capability-based permissions · per-operation authorization · least privilege · explicit authorization for destructive operations · plugin permissions and revocation · audit log · request tracking · secure communication · host trust · root security boundaries · SELinux · background execution · daemon exposure · recovery and rollback.

### 2.7 Technology choice
Options: Rust · Kotlin · C/C++ · hybrid. **Justify on technical grounds, not preference.**
Weigh: Android framework API access, Binder, JNI, `app_process`, filesystem operations, native daemon integration, complexity, maintainability, security, performance, compatibility across Android versions.
- Where Kotlin/Java is better (framework integration), say where and why.
- Where Rust is better (shared infrastructure), say where and why.
- Don't add new languages or dependencies without a reason.
- Reuse whatever ADB Ultimate already decided for framework API access. Check the repo first.

### 2.8 Integration models (evaluate all of them, then recommend one)
1. Separate companion app
2. Feature/module inside ADB Ultimate
3. Separate app on a shared core library
4. Companion talking to ADB Ultimate over a versioned interface
5. Hybrid

Compare them on: pros · cons · security · maintainability · deployment complexity · compatibility · UX.

**Constraints:**
- ADB Ultimate must stay fully usable **without** Ultimate Root installed.
- Ultimate Root should degrade gracefully when ADB Ultimate or some backends are missing, where that's technically possible.

### 2.9 Roadmap
- Respect ADB Ultimate's current state. Don't restart completed milestones. Don't destabilize M3.
- Say what can be shared **now** and what should wait until ADB Ultimate's core matures.
- Keep architecture milestones separate from implementation milestones.
- Use small, testable milestones. Each one needs: **acceptance criteria · build/test requirements · documentation requirements · dependencies**.
- Decide whether a shared SDK or abstraction must exist before Ultimate Root implementation starts.
- For any change ADB Ultimate needs: describe it, explain why, and name the **milestone boundary** where it should land (e.g. after M3).

---

## Step 3 — Write the proposal

**Path:** `docs/ULTIMATE_ROOT_ECOSYSTEM_PROPOSAL.md`. If another location fits the repo better, explain why.

Required sections:
1. Executive summary
2. Current ADB Ultimate architecture (as found in code)
3. Current project status (as found in code and commits)
4. Ultimate Root vision
5. Proposed ecosystem architecture
6. Integration options evaluated
7. Recommended architecture
8. Shared core design
9. Backend abstraction
10. Capability system
11. Root provider architecture
12. Security model
13. Plugin ecosystem
14. Feature boundaries
15. Technology recommendations
16. Integration considerations for current M3 work
17. Roadmap
18. Risks
19. Open technical questions
20. References (verified docs and source, with links or paths)

Writing this one document is the **only** change to the repo.

---

## Deliverable

After writing the proposal, reply with:

1. Recommended architecture
2. Reasoning
3. Most important integration decisions
4. What stays exclusive to ADB Ultimate
5. What is exclusive to Ultimate Root
6. What is shared
7. Whether ADB Ultimate needs changes now or later (and at which milestone boundary)
8. Staged development roadmap
9. Biggest architectural risks and concerns
10. Recommended immediate next step

**Then stop. Implement nothing until approved.**