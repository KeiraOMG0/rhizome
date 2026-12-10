package dev.rhizome.helper;

import android.content.Context;
import android.os.UserHandle;
import android.os.UserManager;

import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import dev.rhizome.proto.Protocol.UserEntry;
import dev.rhizome.proto.Protocol.UserList;

/**
 * users.list: the Android users from UserManager. getAliveUsers() / getUsers() return
 * List<UserInfo> (@TestApi / hidden; MANAGE_USERS, which uid 0 passes). UserInfo is hidden,
 * so its public fields id, name and flags are read by reflection. Flag values from
 * frameworks/base core/java/android/content/pm/UserInfo.java.
 */
final class Users {
    private static final int FLAG_GUEST = 0x4;
    private static final int FLAG_MANAGED_PROFILE = 0x20;
    private static final int FLAG_FULL = 0x400;
    private static final int FLAG_SYSTEM = 0x800;
    private static final int FLAG_PROFILE = 0x1000;

    private Users() {}

    static UserList list(Context ctx) throws Exception {
        UserManager um = ctx.getSystemService(UserManager.class);
        if (um == null) throw new Main.HelperException(dev.rhizome.proto.Protocol.ErrorCode.CAPABILITY_UNAVAILABLE, "users.list", "UserManager is not available");
        List<?> infos = users(um);
        List<UserEntry> out = new ArrayList<>();
        for (Object ui : infos) {
            int id = field(ui, "id", Integer.class, 0);
            String name = field(ui, "name", String.class, "");
            int flags = field(ui, "flags", Integer.class, 0);
            UserHandle h = Packages.handle(id);
            out.add(UserEntry.newBuilder()
                    .setId(id)
                    .setName(name == null ? "" : name)
                    .setRunning(bool(um, "isUserRunning", h))
                    .setUnlocked(bool(um, "isUserUnlocked", h))
                    .setType(type(flags))
                    .build());
        }
        Collections.sort(out, (a, b) -> Integer.compare(a.getId(), b.getId()));
        return UserList.newBuilder().addAllUsers(out).build();
    }

    private static List<?> users(UserManager um) throws Exception {
        for (String name : new String[] {"getAliveUsers", "getUsers"}) {
            try {
                Method m = UserManager.class.getMethod(name);
                return (List<?>) m.invoke(um);
            } catch (NoSuchMethodException ignored) {
                // try the next one
            }
        }
        return (List<?>) UserManager.class.getMethod("getUsers", boolean.class).invoke(um, true);
    }

    private static String type(int flags) {
        if ((flags & FLAG_MANAGED_PROFILE) != 0) return "managed_profile";
        if ((flags & FLAG_PROFILE) != 0) return "profile";
        if ((flags & FLAG_GUEST) != 0) return "guest";
        if ((flags & FLAG_FULL) != 0) return "full";
        if ((flags & FLAG_SYSTEM) != 0) return "system";
        return "";
    }

    private static boolean bool(UserManager um, String method, UserHandle h) {
        try {
            return (Boolean) UserManager.class.getMethod(method, UserHandle.class).invoke(um, h);
        } catch (Exception e) {
            return false;
        }
    }

    private static <T> T field(Object o, String name, Class<T> type, T dflt) {
        try {
            Field f = o.getClass().getField(name);
            Object v = f.get(o);
            return type.isInstance(v) ? type.cast(v) : dflt;
        } catch (Exception e) {
            return dflt;
        }
    }
}
