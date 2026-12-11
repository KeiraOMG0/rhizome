package dev.rhizome.manager.store;

/** A store step failed; the message is meant for the user. */
public final class StoreException extends Exception {
    private static final long serialVersionUID = 1L;

    public StoreException(String message) {
        super(message);
    }

    /** A network failure: the cause is kept, so the manager can tell a blocked network (NetAccess). */
    public StoreException(String message, Throwable cause) {
        super(message, cause);
    }
}
