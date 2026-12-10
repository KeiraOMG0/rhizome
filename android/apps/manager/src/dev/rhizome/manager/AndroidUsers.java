package dev.rhizome.manager;

import dev.rhizome.client.DaemonClient;
import dev.rhizome.proto.Protocol.AppList;
import dev.rhizome.proto.Protocol.AppsListRequest;
import dev.rhizome.proto.Protocol.Request;
import dev.rhizome.proto.Protocol.Response;
import dev.rhizome.proto.Protocol.UserEntry;
import dev.rhizome.proto.Protocol.UserList;
import dev.rhizome.proto.Protocol.UsersListRequest;

/**
 * Android users (multi-user, docs/BACKUP.md "Multi-user"): {@code users.list} and the app list of
 * one user. A daemon without users.list handles user 0 only, so the screens offer other users
 * only when this list has them.
 */
final class AndroidUsers {
    private AndroidUsers() {}

    /** users.list, or null when the daemon is too old (then: user 0 only). */
    static UserList list(DaemonClient c) throws Exception {
        try {
            Response r = c.call("users.list", Request.newBuilder().setUsersList(UsersListRequest.getDefaultInstance()));
            if (r.getResultCase() != Response.ResultCase.USERS) {
                throw new DaemonClient.DaemonException("TRANSPORT", "users.list", "unexpected answer from the daemon (" + r.getResultCase() + ")");
            }
            return r.getUsers();
        } catch (DaemonClient.DaemonException e) {
            if (Daemon.unsupported(e)) return null;
            throw e;
        }
    }

    /** apps.list for {@code user} (user-installed apps). */
    static AppList apps(DaemonClient c, int user) throws Exception {
        if (user == 0) return Daemon.apps(c, false);
        Daemon.need(c, "packages.read", "apps.list", "rhizome apps list --user " + user);
        Response r = c.call("apps.list", Request.newBuilder().setAppsList(AppsListRequest.newBuilder().setUser(user)));
        if (r.getResultCase() != Response.ResultCase.APP_LIST) {
            throw new DaemonClient.DaemonException("TRANSPORT", "apps.list", "unexpected answer from the daemon (" + r.getResultCase() + ")");
        }
        return r.getAppList();
    }

    static String label(UserEntry u) {
        String name = u.getName().isEmpty() ? "User " + u.getId() : u.getName();
        String type = u.getType().replace('_', ' ');
        return u.getId() + ": " + name + (type.isEmpty() ? "" : " (" + type + ")") + (u.getUnlocked() ? "" : " – locked");
    }
}
