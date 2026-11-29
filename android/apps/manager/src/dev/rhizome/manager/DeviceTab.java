package dev.rhizome.manager;

/**
 * Device: diagnostics and performance, as {@code rhizome device ...} and {@code rhizome perf}:
 * Overview (summary cards + live performance card), Performance (live full view and Perfetto
 * traces), Properties, Mounts, Services and Sources (source chains: view, change, reset, ask one
 * source).
 */
final class DeviceTab extends HostTab {
    private static final String[] NAMES = {"Overview", "Performance", "Properties", "Mounts", "Services", "Sources"};

    DeviceTab(MainActivity a) {
        super(a, NAMES, false);
    }

    @Override
    MainActivity.Tab[] children() {
        return new MainActivity.Tab[]{
                new OverviewTab(a),
                new PerfTab(a),
                new DiagListTab(a, "properties"),
                new DiagListTab(a, "mounts"),
                new DiagListTab(a, "services"),
                new SourcesTab(a),
        };
    }
}
