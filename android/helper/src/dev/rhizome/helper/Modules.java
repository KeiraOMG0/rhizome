package dev.rhizome.helper;

import android.content.Context;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageInfo;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.os.Bundle;

import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

import dev.rhizome.proto.Protocol.ModuleCandidate;
import dev.rhizome.proto.Protocol.ModuleCandidates;

/**
 * Internal "modules.scan" (daemon -> helper only; the daemon never routes it for clients):
 * every installed package whose {@code <application>} has a {@code rhizome.module} meta-data
 * entry, with its raw {@code rhizome.module*} values as strings. The daemon validates them.
 */
@SuppressWarnings("deprecation") // int-flag overloads: still supported, and needed for API 29-32
final class Modules {
    static final String KEY = "rhizome.module";
    private final PackageManager pm;

    Modules(Context ctx) {
        this.pm = ctx.getPackageManager();
    }

    ModuleCandidates scan() {
        int flags = PackageManager.GET_META_DATA | PackageManager.GET_SIGNING_CERTIFICATES;
        List<PackageInfo> all = pm.getInstalledPackages(flags);
        List<ModuleCandidate> out = new ArrayList<>();
        for (PackageInfo pi : all) {
            ApplicationInfo ai = pi.applicationInfo;
            if (ai == null || ai.metaData == null || !ai.metaData.containsKey(KEY)) continue;
            out.add(candidate(pi, ai.metaData));
        }
        Collections.sort(out, (a, b) -> a.getPackage().compareTo(b.getPackage()));
        return ModuleCandidates.newBuilder().addAllCandidates(out).build();
    }

    private static ModuleCandidate candidate(PackageInfo pi, Bundle meta) {
        ModuleCandidate.Builder b = ModuleCandidate.newBuilder()
                .setPackage(pi.packageName)
                .setVersionName(pi.versionName == null ? "" : pi.versionName)
                .setVersionCode(pi.getLongVersionCode())
                .setApkPath(pi.applicationInfo.sourceDir == null ? "" : pi.applicationInfo.sourceDir);
        for (String k : meta.keySet()) {
            if (!k.equals(KEY) && !k.startsWith(KEY + ".")) continue;
            Object v = meta.get(k); // android:value="1" arrives as an Integer, text as a String
            b.putMetaData(k, v == null ? "" : String.valueOf(v));
        }
        try {
            SigningInfo si = pi.signingInfo;
            if (si == null) {
                b.setProblem("no signing information");
            } else if (si.hasMultipleSigners()) {
                b.setProblem("signed by several certificates; modules must have exactly one signer");
            } else {
                Signature[] history = si.getSigningCertificateHistory();
                if (history == null || history.length == 0) {
                    b.setProblem("no signing certificate");
                } else {
                    // history is oldest-first; the current certificate is the last one
                    b.setCertSha256(sha256(history[history.length - 1].toByteArray()));
                }
            }
        } catch (Exception e) {
            b.setProblem("cannot read the signing certificate: " + e);
        }
        return b.build();
    }

    private static String sha256(byte[] in) throws Exception {
        byte[] d = MessageDigest.getInstance("SHA-256").digest(in);
        StringBuilder sb = new StringBuilder();
        for (byte x : d) sb.append(String.format("%02x", x & 0xff));
        return sb.toString();
    }
}
