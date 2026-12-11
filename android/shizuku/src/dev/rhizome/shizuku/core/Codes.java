package dev.rhizome.shizuku.core;

/**
 * Wire constants of the Shizuku server API that Rhizome implements (docs/SHIZUKU.md).
 *
 * Source: RikkaApps/Shizuku-API (MIT), commit 5ab1d6f: aidl/.../IShizukuService.aidl,
 * IShizukuApplication.aidl, IRemoteProcess.aidl, api/.../ShizukuApiConstants.java,
 * provider/.../ShizukuProvider.java. Transaction codes are FIRST_CALL_TRANSACTION (1) + the
 * AIDL method id. These strings are protocol identifiers that client apps compiled against the
 * Shizuku API look for; Rhizome uses them only to be compatible, not as branding.
 */
public final class Codes {
    private Codes() {}

    /** ShizukuApiConstants.SERVER_VERSION / SERVER_PATCH_VERSION implemented here. */
    public static final int SERVER_VERSION = 13;
    public static final int SERVER_PATCH_VERSION = 6;
    /** Reported to clients that attach with the pre-13 call (no api version): they expect 12. */
    public static final int LEGACY_SERVER_VERSION = 12;

    public static final String SERVICE = "moe.shizuku.server.IShizukuService";
    public static final String APPLICATION = "moe.shizuku.server.IShizukuApplication";
    public static final String REMOTE_PROCESS = "moe.shizuku.server.IRemoteProcess";
    public static final String SERVICE_CONNECTION = "moe.shizuku.server.IShizukuServiceConnection";

    // IShizukuService
    public static final int TRANSACT_REMOTE = 1; // ShizukuApiConstants.BINDER_TRANSACTION_transact
    public static final int GET_VERSION = 3;
    public static final int GET_UID = 4;
    public static final int CHECK_PERMISSION = 5;
    public static final int NEW_PROCESS = 8;
    public static final int GET_SELINUX_CONTEXT = 9;
    public static final int GET_SYSTEM_PROPERTY = 10;
    public static final int SET_SYSTEM_PROPERTY = 11;
    public static final int ADD_USER_SERVICE = 12;
    public static final int REMOVE_USER_SERVICE = 13;
    public static final int ATTACH_APPLICATION_LEGACY = 14; // API <= 12: (IShizukuApplication, String packageName)
    public static final int REQUEST_PERMISSION = 15;
    public static final int CHECK_SELF_PERMISSION = 16;
    public static final int SHOULD_SHOW_RATIONALE = 17;
    public static final int ATTACH_APPLICATION = 18;
    public static final int EXIT = 101;
    public static final int ATTACH_USER_SERVICE = 102;
    public static final int DISPATCH_PACKAGE_CHANGED = 103;
    public static final int IS_HIDDEN = 104;
    public static final int DISPATCH_PERMISSION_CONFIRMATION_RESULT = 105;
    public static final int GET_FLAGS_FOR_UID = 106;
    public static final int UPDATE_FLAGS_FOR_UID = 107;

    // IShizukuApplication (oneway)
    public static final int APP_BIND_APPLICATION = 2;
    public static final int APP_DISPATCH_REQUEST_PERMISSION_RESULT = 3;

    // IShizukuServiceConnection (oneway)
    public static final int CONN_CONNECTED = 1;
    public static final int CONN_DIED = 2;

    /** Sent (oneway) to a user service before it is removed: ShizukuApiConstants.USER_SERVICE_TRANSACTION_destroy. */
    public static final int USER_SERVICE_TRANSACTION_DESTROY = 16777115;

    // IRemoteProcess
    public static final int RP_GET_OUTPUT_STREAM = 1;
    public static final int RP_GET_INPUT_STREAM = 2;
    public static final int RP_GET_ERROR_STREAM = 3;
    public static final int RP_WAIT_FOR = 4;
    public static final int RP_EXIT_VALUE = 5;
    public static final int RP_DESTROY = 6;
    public static final int RP_ALIVE = 7;
    public static final int RP_WAIT_FOR_TIMEOUT = 8;

    // Bundle keys
    public static final String ATTACH_PACKAGE_NAME = "shizuku:attach-package-name";
    public static final String ATTACH_API_VERSION = "shizuku:attach-api-version";
    public static final String REPLY_VERSION = "shizuku:attach-reply-version";
    public static final String REPLY_PATCH_VERSION = "shizuku:attach-reply-patch-version";
    public static final String REPLY_UID = "shizuku:attach-reply-uid";
    public static final String REPLY_SECONTEXT = "shizuku:attach-reply-secontext";
    public static final String REPLY_PERMISSION_GRANTED = "shizuku:attach-reply-permission-granted";
    public static final String REPLY_SHOULD_SHOW_RATIONALE = "shizuku:attach-reply-should-show-request-permission-rationale";
    public static final String PERMISSION_REPLY_ALLOWED = "shizuku:request-permission-reply-allowed";
    public static final String PERMISSION_REPLY_ONETIME = "shizuku:request-permission-reply-is-onetime";

    // User service arguments (ShizukuApiConstants.USER_SERVICE_ARG_*)
    public static final String US_COMPONENT = "shizuku:user-service-arg-component";
    public static final String US_TAG = "shizuku:user-service-arg-tag";
    public static final String US_DEBUGGABLE = "shizuku:user-service-arg-debuggable";
    public static final String US_VERSION_CODE = "shizuku:user-service-arg-version-code";
    public static final String US_PROCESS_NAME = "shizuku:user-service-arg-process-name";
    public static final String US_NO_CREATE = "shizuku:user-service-arg-no-create";
    public static final String US_DAEMON = "shizuku:user-service-arg-daemon";
    public static final String US_USE_32_BIT = "shizuku:user-service-arg-use-32-bit-app-process";
    public static final String US_REMOVE = "shizuku:user-service-remove";
    public static final String US_TOKEN = "shizuku:user-service-arg-token";

    // Client discovery and binder delivery (ShizukuProvider)
    public static final String CLIENT_PERMISSION = "moe.shizuku.manager.permission.API_V23";
    public static final String PROVIDER_SUFFIX = ".shizuku";
    public static final String PROVIDER_METHOD_SEND_BINDER = "sendBinder";
    public static final String EXTRA_BINDER = "moe.shizuku.privileged.api.intent.extra.BINDER";
    /** ShizukuProvider.METHOD_GET_BINDER: the provider returns the binder its process holds. */
    public static final String PROVIDER_METHOD_GET_BINDER = "getBinder";

    // The real Shizuku app (never a client of Rhizome; docs/SHIZUKU.md "Coexistence")
    public static final String SHIZUKU_MANAGER_PACKAGE = "moe.shizuku.privileged.api";
    public static final String SHIZUKU_MANAGER_PERMISSION = "moe.shizuku.manager.permission.MANAGER";

    // Sui's bridge in system_server (Shizuku-API rikka/sui/Sui.java): transact on "activity"
    public static final int SUI_BRIDGE_CODE = ('_' << 24) | ('S' << 16) | ('U' << 8) | 'I';
    public static final String SUI_BRIDGE_DESCRIPTOR = "android.app.IActivityManager";
    public static final int SUI_ACTION_GET_BINDER = 2;

    /** Name of the method behind a transaction code, for logs. */
    public static String name(int code) {
        switch (code) {
            case TRANSACT_REMOTE: return "transactRemote";
            case GET_VERSION: return "getVersion";
            case GET_UID: return "getUid";
            case CHECK_PERMISSION: return "checkPermission";
            case NEW_PROCESS: return "newProcess";
            case GET_SELINUX_CONTEXT: return "getSELinuxContext";
            case GET_SYSTEM_PROPERTY: return "getSystemProperty";
            case SET_SYSTEM_PROPERTY: return "setSystemProperty";
            case ADD_USER_SERVICE: return "addUserService";
            case REMOVE_USER_SERVICE: return "removeUserService";
            case ATTACH_APPLICATION_LEGACY: return "attachApplication(legacy)";
            case REQUEST_PERMISSION: return "requestPermission";
            case CHECK_SELF_PERMISSION: return "checkSelfPermission";
            case SHOULD_SHOW_RATIONALE: return "shouldShowRequestPermissionRationale";
            case ATTACH_APPLICATION: return "attachApplication";
            case EXIT: return "exit";
            case ATTACH_USER_SERVICE: return "attachUserService";
            case DISPATCH_PACKAGE_CHANGED: return "dispatchPackageChanged";
            case IS_HIDDEN: return "isHidden";
            case DISPATCH_PERMISSION_CONFIRMATION_RESULT: return "dispatchPermissionConfirmationResult";
            case GET_FLAGS_FOR_UID: return "getFlagsForUid";
            case UPDATE_FLAGS_FOR_UID: return "updateFlagsForUid";
            default: return "code " + code;
        }
    }

    /** Whether the method needs an approved caller (mirrors the upstream server's enforceCallingPermission). */
    public static boolean privileged(int code) {
        switch (code) {
            case TRANSACT_REMOTE:
            case GET_VERSION:
            case GET_UID:
            case CHECK_PERMISSION:
            case NEW_PROCESS:
            case GET_SELINUX_CONTEXT:
            case GET_SYSTEM_PROPERTY:
            case SET_SYSTEM_PROPERTY:
            case ADD_USER_SERVICE:
            case REMOVE_USER_SERVICE:
                return true;
            default:
                return false;
        }
    }

    /**
     * Methods only the Shizuku manager app may call upstream; Rhizome has no such app: always
     * refused. (attachUserService is the manager's relay upstream; Rhizome accepts it only from
     * its own user service processes, see Server.)
     */
    public static boolean managerOnly(int code) {
        return code == EXIT || code == GET_FLAGS_FOR_UID || code == UPDATE_FLAGS_FOR_UID;
    }

    /** Whether a package is the Shizuku manager app (or a fork holding its manager permission). */
    public static boolean isShizukuManager(String pkg, String[] requestedPermissions) {
        if (SHIZUKU_MANAGER_PACKAGE.equals(pkg)) return true;
        if (requestedPermissions != null) for (String p : requestedPermissions) if (SHIZUKU_MANAGER_PERMISSION.equals(p)) return true;
        return false;
    }

    /** Rhizome's own manager app: it declares {@code <pkg>.shizuku} only to receive the real
     *  Shizuku app's binder for no-root mode (docs/NOROOT.md); Rhizome's servers never serve it. */
    public static final String RHIZOME_MANAGER_PACKAGE = "dev.rhizome.manager";

    /** Packages Rhizome's servers never treat as clients: a server's manager, or Rhizome's manager. */
    public static boolean neverServed(String pkg, String[] requestedPermissions) {
        return RHIZOME_MANAGER_PACKAGE.equals(pkg) || isShizukuManager(pkg, requestedPermissions);
    }

    /** Version a client is told in bindApplication. */
    public static int replyVersion(int clientApiVersion) {
        return clientApiVersion == -1 ? LEGACY_SERVER_VERSION : SERVER_VERSION;
    }

    /** transactRemote carries an explicit flags int only for clients of API 13 or later. */
    public static boolean transactCarriesFlags(int clientApiVersion) {
        return clientApiVersion >= 13;
    }
}
