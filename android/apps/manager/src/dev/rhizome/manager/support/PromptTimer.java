package dev.rhizome.manager.support;

/**
 * How long the grant prompt can still be answered before the daemon stops waiting
 * (docs/MANAGER.md "Android permissions and the prompts"). The daemon waits
 * {@code grants.prompt_timeout} seconds (5-120, default 30) from the request; after that the
 * app's connection gets TIMEOUT and the request stays pending in More › App access, so the
 * prompt counts down to that moment instead of a fixed 30 s. Pure Java, host-tested
 * (PromptTimerTest).
 */
public final class PromptTimer {
    private PromptTimer() {}

    /** The daemon's default and bounds for grants.prompt_timeout (android/daemon/src/config.rs). */
    public static final int DEFAULT_SECS = 30, MIN_SECS = 5, MAX_SECS = 120;

    /** The timeout in seconds from the setting's value in use; the default when unknown or out of range. */
    public static int timeoutSecs(String running) {
        if (running == null) return DEFAULT_SECS;
        String s = running.trim();
        if (s.isEmpty() || s.length() > 4 || !s.chars().allMatch(Character::isDigit)) return DEFAULT_SECS;
        int v = Integer.parseInt(s);
        return v < MIN_SECS || v > MAX_SECS ? DEFAULT_SECS : v;
    }

    /**
     * Milliseconds left to answer: from the request time (daemon wall clock, ms) plus the timeout,
     * measured with this phone's clock. A missing or implausible request time (0, in the future,
     * or older than the timeout already) falls back to the whole timeout, never below one second,
     * so a prompt that just opened is never closed at once by a clock difference.
     */
    public static long millisLeft(long requestedAtMs, int timeoutSecs, long nowMs) {
        long whole = timeoutSecs * 1000L;
        if (requestedAtMs <= 0 || requestedAtMs > nowMs) return whole;
        long left = requestedAtMs + whole - nowMs;
        if (left <= 0) return whole; // clocks disagree; the daemon's own timeout still decides
        return Math.max(1000L, left);
    }

    /** The countdown line under the prompt. */
    public static String countdownText(long millisLeft) {
        long s = Math.max(0, millisLeft / 1000);
        return "Rhizome waits " + s + " s for your answer; after that the request stays in More › App access";
    }
}
