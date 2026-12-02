package dev.rhizome.shizuku.core;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * The server's view of who may do what (pure Java; host-tested by PolicyTest). The daemon owns
 * the decisions (shizuku.json, prompts); this class caches them per uid, holds the attached
 * client processes and the requestPermission calls waiting for an answer, and applies the
 * serving rule (same as the daemon's policy::may_serve):
 *
 *   a server at level L runs privileged calls for an app only if the app is allowed at a level
 *   >= L. The shell server may serve an app later approved for root (less privilege, until the
 *   app restarts); the root server never serves an app approved only for shell.
 *
 * Thread-safe: every method is synchronized (binder threads, the channel thread, observers).
 */
public final class Policy {
    public static final String SHELL = "shell";
    public static final String ROOT = "root";

    /** 0 = shell, 1 = root; -1 = unknown level. */
    public static int rank(String level) {
        if (SHELL.equals(level) || "".equals(level)) return 0;
        if (ROOT.equals(level)) return 1;
        return -1;
    }

    public static boolean mayServe(String serverLevel, Decision d) {
        return d != null && d.allowed() && rank(d.level) >= rank(serverLevel) && rank(serverLevel) >= 0;
    }

    /** A decision as the daemon sent it: "allowed" (with level) | "denied" | "ask". */
    public static final class Decision {
        public final String decision;
        public final String level;
        public final boolean onetime;

        public Decision(String decision, String level, boolean onetime) {
            this.decision = decision == null ? "ask" : decision;
            this.level = level == null ? "" : level;
            this.onetime = onetime;
        }

        public boolean allowed() {
            return "allowed".equals(decision);
        }

        public boolean denied() {
            return "denied".equals(decision);
        }

        @Override
        public String toString() {
            return allowed() ? decision + "/" + level : decision;
        }
    }

    /** One attached client process. {@code app} is the IShizukuApplication binder (opaque here). */
    public static final class Client {
        public final int uid;
        public final int pid;
        public final String packageName;
        public final int apiVersion;
        public final Object app;
        final Set<String> audited = new HashSet<>();

        public Client(int uid, int pid, String packageName, int apiVersion, Object app) {
            this.uid = uid;
            this.pid = pid;
            this.packageName = packageName;
            this.apiVersion = apiVersion;
            this.app = app;
        }
    }

    /** A requestPermission call waiting for the owner. */
    public static final class Waiting {
        public final int uid;
        public final int pid;
        public final int requestCode;

        Waiting(int uid, int pid, int requestCode) {
            this.uid = uid;
            this.pid = pid;
            this.requestCode = requestCode;
        }
    }

    private final String level;
    private final Map<Integer, Decision> decisions = new HashMap<>();
    private final Map<Integer, Client> clients = new HashMap<>(); // by pid
    private final List<Waiting> waiting = new ArrayList<>();
    private final Set<Integer> delivered = new HashSet<>(); // uids our binder was sent to

    public Policy(String level) {
        if (rank(level) < 0 || "".equals(level)) throw new IllegalArgumentException("level " + level);
        this.level = level;
    }

    public String level() {
        return level;
    }

    public synchronized Decision cached(int uid) {
        return decisions.get(uid);
    }

    /** Stores what the daemon said. A one-time allow is kept over a later "ask" for the same uid
     *  (the daemon does not store one-time decisions). */
    public synchronized void remember(int uid, Decision d) {
        Decision old = decisions.get(uid);
        if (old != null && old.onetime && old.allowed() && "ask".equals(d.decision)) return;
        decisions.put(uid, d);
    }

    public synchronized boolean mayServe(int uid) {
        return mayServe(level, decisions.get(uid));
    }

    /** All processes of the uid are gone: forget its cached decision (one-time allows end here)
     *  and that we delivered to it. */
    public synchronized void uidGone(int uid) {
        decisions.remove(uid);
        delivered.remove(uid);
        waiting.removeIf(w -> w.uid == uid);
    }

    // ---- delivery bookkeeping

    /** True if the binder should be sent now (not yet sent to this uid since it became active). */
    public synchronized boolean markDelivered(int uid) {
        return delivered.add(uid);
    }

    public synchronized void clearDelivered(int uid) {
        delivered.remove(uid);
    }

    // ---- clients

    public synchronized void attach(Client c) {
        clients.put(c.pid, c);
    }

    public synchronized Client client(int pid) {
        return clients.get(pid);
    }

    public synchronized void detach(int pid) {
        clients.remove(pid);
        waiting.removeIf(w -> w.pid == pid);
    }

    public synchronized List<Client> clients() {
        return new ArrayList<>(clients.values());
    }

    public synchronized List<Client> clientsOf(int uid) {
        List<Client> out = new ArrayList<>();
        for (Client c : clients.values()) if (c.uid == uid) out.add(c);
        return out;
    }

    /** True the first time this client process uses {@code what} (audit once per process). */
    public synchronized boolean firstUse(int pid, String what) {
        Client c = clients.get(pid);
        if (c == null) return true;
        if (c.audited.size() > 512) return false; // bounded; enough for an audit trail
        return c.audited.add(what);
    }

    // ---- waiting requestPermission calls

    public synchronized void addWaiting(int uid, int pid, int requestCode) {
        for (Waiting w : waiting) if (w.pid == pid && w.requestCode == requestCode) return;
        if (waiting.size() >= 256) waiting.remove(0);
        waiting.add(new Waiting(uid, pid, requestCode));
    }

    /** Removes and returns the waiting calls of {@code uid}. */
    public synchronized List<Waiting> takeWaiting(int uid) {
        List<Waiting> out = new ArrayList<>();
        for (Waiting w : waiting) if (w.uid == uid) out.add(w);
        waiting.removeAll(out);
        return out;
    }

    /**
     * What to do with the attached processes of a uid when its decision changes from
     * {@code before} to {@code after}: KEEP, or STOP (they could use privileges here before and
     * cannot now: force-stop the app so it restarts and gets the right binder, like the upstream
     * server does when access is revoked).
     */
    public static final int KEEP = 0;
    public static final int STOP = 1;

    public int onChange(Decision before, Decision after) {
        boolean could = mayServe(level, before);
        boolean can = mayServe(level, after);
        return could && !can ? STOP : KEEP;
    }
}
