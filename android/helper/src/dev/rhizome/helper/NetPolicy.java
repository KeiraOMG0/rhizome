package dev.rhizome.helper;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;

import dev.rhizome.proto.Protocol.ErrorCode;
import dev.rhizome.proto.Protocol.ManagerNetwork;
import dev.rhizome.proto.Protocol.ManagerNetworkHelperRequest;
import dev.rhizome.proto.Protocol.PolicyConstant;

/**
 * Internal operations "manager.network.query" / "manager.network.remove" (sent only by the
 * daemon's manager.network.get / manager.network.allow, which resolves the uid of the pinned
 * manager and decides which bits may go; see android/daemon/src/netpolicy.rs).
 *
 * <p>Framework calls (frameworks/base core/java/android/net/INetworkPolicyManager.aidl):
 * {@code int getUidPolicy(int uid)}, {@code void removeUidPolicy(int uid, int policy)} (both
 * MANAGE_NETWORK_POLICY, which uid 0 passes) and {@code boolean isUidNetworkingBlocked(int uid,
 * boolean meteredNetwork)} (API 28+; optional). The POLICY_* constants come from
 * {@code android.net.NetworkPolicyManager} by reflection, so the daemon sees exactly what this
 * framework defines (LineageOS-style ROMs add POLICY_REJECT_*). Nothing here decides anything.
 */
final class NetPolicy {
    private NetPolicy() {}

    static ManagerNetwork handle(String op, ManagerNetworkHelperRequest r) throws Exception {
        int uid = r.getUid();
        if (uid < 10000) throw new Main.HelperException(ErrorCode.INVALID_REQUEST, op, "not an app uid: " + uid);
        Object npm = Hidden.service("netpolicy", "android.net.INetworkPolicyManager");
        if (npm == null) throw new Main.HelperException(ErrorCode.CAPABILITY_UNAVAILABLE, op, "the netpolicy service is not available");
        if (op.equals("manager.network.remove") && r.getRemoveBits() != 0) {
            Method remove;
            try {
                remove = npm.getClass().getMethod("removeUidPolicy", int.class, int.class);
            } catch (NoSuchMethodException e) {
                throw new Main.HelperException(ErrorCode.UNSUPPORTED_OPERATION, op, "INetworkPolicyManager.removeUidPolicy is not available on this Android");
            }
            remove.invoke(npm, uid, r.getRemoveBits());
        }
        ManagerNetwork.Builder b = ManagerNetwork.newBuilder().setUid(uid);
        try {
            b.setPolicy((Integer) npm.getClass().getMethod("getUidPolicy", int.class).invoke(npm, uid));
        } catch (NoSuchMethodException e) {
            throw new Main.HelperException(ErrorCode.UNSUPPORTED_OPERATION, op, "INetworkPolicyManager.getUidPolicy is not available on this Android");
        }
        int blocked = -1;
        try {
            blocked = ((Boolean) npm.getClass().getMethod("isUidNetworkingBlocked", int.class, boolean.class).invoke(npm, uid, false)) ? 1 : 0;
        } catch (Throwable ignored) {
            // optional
        }
        b.setNetworkingBlocked(blocked);
        try {
            Class<?> c = Class.forName("android.net.NetworkPolicyManager");
            for (Field f : c.getDeclaredFields()) {
                int m = f.getModifiers();
                if (!Modifier.isStatic(m) || f.getType() != int.class || !f.getName().startsWith("POLICY_")) continue;
                f.setAccessible(true);
                b.addConstants(PolicyConstant.newBuilder().setName(f.getName()).setValue(f.getInt(null)));
            }
        } catch (Throwable t) {
            b.setNote("cannot read NetworkPolicyManager constants: " + t);
        }
        return b.build();
    }
}
