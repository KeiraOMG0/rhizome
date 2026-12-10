package dev.rhizome.shizuku.core;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.UUID;

/**
 * Shizuku user services (Shizuku.bindUserService / unbindUserService / peekUserService; pure
 * Java, host-tested by ShizukuCoreTest). The same rules as the upstream server-shared
 * UserServiceManager / UserServiceRecord (RikkaApps/Shizuku-API, MIT):
 *
 * - a record per (caller uid, package, tag or class name); a different version code, or a dead
 *   service, replaces the record;
 * - the service runs in its own app_process at this server's identity, loading the app's class
 *   from its APK; it reports back with attachUserService(token);
 * - connections (IShizukuServiceConnection) get connected(binder); a non-daemon service is
 *   removed when its last connection dies; a service that does not report back within
 *   {@link #START_TIMEOUT_MS} is removed;
 * - removal sends USER_SERVICE_TRANSACTION_destroy (oneway) and, unlike upstream, then kills
 *   the process after a grace period, so nothing privileged outlives a revoke or a shutdown.
 *
 * Side effects go through {@link Host} (binder calls, processes), so the rules can be tested
 * on a computer. Thread-safe: every public method is synchronized.
 */
public final class UserServices {
    public static final long START_TIMEOUT_MS = 30_000;
    public static final int MAX_PER_UID = 16;
    public static final int MAX_TOTAL = 64;

    /** Side effects; objects are opaque here (IBinder / Process on Android). */
    public interface Host {
        /** Starts the service process for {@code r}; returns its handle. */
        Object start(Record r) throws Exception;

        /** IShizukuServiceConnection.connected(service), oneway. */
        void connected(Object conn, Object service);

        /** USER_SERVICE_TRANSACTION_destroy to the service, oneway. */
        void destroy(Object service);

        /** Kills the process after a grace period (now if {@code now}). */
        void kill(Object process, boolean now);

        boolean alive(Object binder);

        /** Calls {@code onDeath} (on another thread) when the binder's process dies. */
        void watch(Object binder, Runnable onDeath);
    }

    /** What the client asked for (the UserServiceArgs Bundle). */
    public static final class Args {
        public String packageName;
        public String className;
        public String tag;
        public String processSuffix;
        public int versionCode = 1;
        public boolean daemon = true;
        public boolean noCreate;
        public boolean debuggable;
        public boolean use32Bit;
    }

    public static final class Record {
        public final String key;
        public final String token;
        public final int uid;
        public final String packageName;
        public final String className;
        public final String processSuffix;
        public final int versionCode;
        public final boolean use32Bit;
        boolean daemon;
        Object service;
        Object process;
        long deadline;
        final List<Object> conns = new ArrayList<>();

        Record(String key, int uid, Args a, long now) {
            this.key = key;
            this.token = UUID.randomUUID() + "-" + now;
            this.uid = uid;
            this.packageName = a.packageName;
            this.className = a.className;
            this.processSuffix = a.processSuffix;
            this.versionCode = a.versionCode;
            this.use32Bit = a.use32Bit;
            this.daemon = a.daemon;
        }

        public boolean daemon() {
            return daemon;
        }

        public int connections() {
            return conns.size();
        }

        public boolean hasService() {
            return service != null;
        }
    }

    private final Host host;
    private final Map<String, Record> records = new LinkedHashMap<>();

    public UserServices(Host host) {
        this.host = host;
    }

    /** Key of a service: per caller uid (upstream: per package), then tag or class. */
    public static String key(int uid, String pkg, String className, String tag) {
        return uid + ":" + pkg + ":" + (tag != null ? tag : className);
    }

    /** Process name suffix as given, restricted to characters a process name can hold. */
    public static String processSuffix(String s) {
        if (s == null || s.isEmpty()) return "user_service";
        StringBuilder b = new StringBuilder();
        for (char c : s.toCharArray()) b.append(Character.isLetterOrDigit(c) || c == '_' || c == '.' || c == '-' ? c : '_');
        return b.length() > 64 ? b.substring(0, 64) : b.toString();
    }

    private boolean starting(Record r, long now) {
        return r.service == null && r.process != null && now < r.deadline;
    }

    private boolean serviceAlive(Record r) {
        return r.service != null && host.alive(r.service);
    }

    /**
     * addUserService. Returns the transaction's int result: 0 when (being) bound; with noCreate,
     * the running service's version (API >= 13 clients) or 0 (older), else -1 (>= 13) or 1.
     */
    public synchronized int add(int uid, int clientApi, Object conn, Args a, long now) throws Exception {
        if (conn == null) throw new IllegalArgumentException("connection is null");
        if (a.packageName == null || a.className == null || a.className.isEmpty()) throw new IllegalArgumentException("component is null");
        expire(now);
        String key = key(uid, a.packageName, a.className, a.tag);
        Record r = records.get(key);
        if (a.noCreate) {
            if (r != null) {
                register(r, conn);
                if (serviceAlive(r)) {
                    host.connected(conn, r.service);
                    return clientApi >= 13 ? r.versionCode : 0;
                }
            }
            return clientApi >= 13 ? -1 : 1;
        }
        if (r != null && (r.versionCode != a.versionCode || (!starting(r, now) && !serviceAlive(r)))) {
            removeLocked(r, false);
            r = null;
        }
        if (r == null) {
            int mine = 0;
            for (Record o : records.values()) if (o.uid == uid) mine++;
            if (mine >= MAX_PER_UID || records.size() >= MAX_TOTAL) throw new IllegalStateException("too many user services");
            a.processSuffix = processSuffix(a.processSuffix);
            r = new Record(key, uid, a, now);
            records.put(key, r);
        } else {
            r.daemon = a.daemon;
        }
        register(r, conn);
        if (serviceAlive(r)) {
            host.connected(conn, r.service);
        } else if (!starting(r, now)) {
            r.deadline = now + START_TIMEOUT_MS;
            try {
                r.process = host.start(r);
            } catch (Exception e) {
                records.remove(key);
                throw e;
            }
        }
        return 0;
    }

    private void register(Record r, Object conn) {
        if (r.conns.contains(conn)) return;
        r.conns.add(conn);
        host.watch(conn, () -> connectionDied(conn));
    }

    /** removeUserService: 1 if there is no such service, else 0. {@code conn} may be null. */
    public synchronized int remove(int uid, Object conn, String pkg, String className, String tag, boolean remove) {
        Record r = records.get(key(uid, pkg, className, tag));
        if (r == null) return 1;
        if (remove) removeLocked(r, false);
        else r.conns.remove(conn);
        return 0;
    }

    /** attachUserService from the service process: true if the token is ours. */
    public synchronized boolean attach(String token, Object service) {
        if (token == null || service == null) return false;
        for (Record r : records.values()) {
            if (!r.token.equals(token)) continue;
            if (r.service != null) return false; // reported twice: refuse the second binder
            r.service = service;
            host.watch(service, () -> serviceDied(r));
            for (Object c : r.conns) host.connected(c, service);
            return true;
        }
        return false;
    }

    synchronized void serviceDied(Record r) {
        if (records.get(r.key) == r) {
            records.remove(r.key);
            host.kill(r.process, true);
        }
    }

    public synchronized void connectionDied(Object conn) {
        for (Record r : new ArrayList<>(records.values())) {
            if (!r.conns.remove(conn)) continue;
            if (!r.daemon && r.conns.isEmpty()) removeLocked(r, false);
        }
    }

    /** Removes the services of a uid (its access was revoked); returns how many. */
    public synchronized int removeUid(int uid) {
        int n = 0;
        for (Record r : new ArrayList<>(records.values())) {
            if (r.uid != uid) continue;
            removeLocked(r, false);
            n++;
        }
        return n;
    }

    /** Removes everything (server shutdown): destroy, then kill at once. */
    public synchronized void removeAll() {
        for (Record r : new ArrayList<>(records.values())) removeLocked(r, true);
    }

    /** Drops records whose service never reported back. */
    public synchronized void expire(long now) {
        for (Record r : new ArrayList<>(records.values())) {
            if (r.service == null && r.process != null && now >= r.deadline) removeLocked(r, true);
        }
    }

    private void removeLocked(Record r, boolean now) {
        records.remove(r.key);
        if (r.service != null && host.alive(r.service)) host.destroy(r.service);
        if (r.process != null) host.kill(r.process, now);
        r.conns.clear();
    }

    public synchronized int count() {
        return records.size();
    }

    public synchronized List<Record> all() {
        return new ArrayList<>(records.values());
    }
}
