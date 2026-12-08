package one.feathery.panel;

import java.util.Arrays;

/** Base of the state objects: equality by fields, so only what changed gets redrawn. */
abstract class Value {
    abstract Object[] fields();

    @Override
    public final boolean equals(Object other) {
        return other != null && other.getClass() == getClass()
                && Arrays.equals(fields(), ((Value) other).fields());
    }

    @Override
    public final int hashCode() {
        return Arrays.hashCode(fields());
    }
}
