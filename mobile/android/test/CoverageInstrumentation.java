package dev.seven.prototype;

/** Configure offline instrumentation before Android constructs the instrumented superclass. */
public final class CoverageInstrumentation extends CoverageProbe {
    static {
        System.setProperty("jacoco-agent.output", "none");
        System.setProperty("jacoco-agent.dumponexit", "false");
    }
}
