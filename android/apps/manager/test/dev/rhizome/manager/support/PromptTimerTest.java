package dev.rhizome.manager.support;

/** Host test (plain java, run by scripts/build_apks.py) for PromptTimer. */
public final class PromptTimerTest {
    private static int checks;

    private static void check(boolean ok, String what) {
        checks++;
        if (!ok) throw new AssertionError(what);
    }

    public static void main(String[] args) {
        // grants.prompt_timeout as settings.get reports it ("running" value).
        check(PromptTimer.timeoutSecs("30") == 30, "default value");
        check(PromptTimer.timeoutSecs(" 120 ") == 120, "max, trimmed");
        check(PromptTimer.timeoutSecs("5") == 5, "min");
        check(PromptTimer.timeoutSecs("4") == 30, "below min -> default");
        check(PromptTimer.timeoutSecs("121") == 30, "above max -> default");
        check(PromptTimer.timeoutSecs("") == 30, "empty -> default");
        check(PromptTimer.timeoutSecs(null) == 30, "unknown (old daemon) -> default");
        check(PromptTimer.timeoutSecs("-10") == 30, "negative -> default");
        check(PromptTimer.timeoutSecs("99999999999") == 30, "huge -> default");
        check(PromptTimer.timeoutSecs("1e2") == 30, "not a plain number -> default");

        long now = 1_797_066_901_205L;
        check(PromptTimer.millisLeft(now - 4_000, 30, now) == 26_000, "4 s after the request: 26 s left");
        check(PromptTimer.millisLeft(now, 120, now) == 120_000, "just requested, 120 s");
        check(PromptTimer.millisLeft(now - 29_500, 30, now) == 1_000, "never below one second");
        check(PromptTimer.millisLeft(now - 40_000, 30, now) == 30_000, "already past: whole timeout (the daemon decides)");
        check(PromptTimer.millisLeft(0, 30, now) == 30_000, "no request time");
        check(PromptTimer.millisLeft(now + 5_000, 30, now) == 30_000, "request time in the future");

        check(PromptTimer.countdownText(25_400).startsWith("Rhizome waits 25 s"), "countdown text");
        check(PromptTimer.countdownText(25_400).contains("App access"), "says where the request goes");
        check(PromptTimer.countdownText(-5).startsWith("Rhizome waits 0 s"), "never negative");
        System.out.println("PromptTimerTest: " + checks + " checks passed");
    }
}
