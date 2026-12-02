package dev.rhizome.shizuku;

import android.os.Binder;
import android.os.IBinder;
import android.os.Parcel;
import android.os.ParcelFileDescriptor;
import android.os.Parcelable;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.concurrent.TimeUnit;

import dev.rhizome.shizuku.core.Codes;

/**
 * {@code moe.shizuku.server.IRemoteProcess} for a process started by newProcess, hand-written
 * (Shizuku-API IRemoteProcess.aidl, codes 1-8). Streams are pipes pumped by threads, like the
 * upstream server. The process is destroyed when the client app dies.
 */
final class RemoteProcess extends Binder implements IBinder.DeathRecipient {
    private final Process process;
    private final IBinder client;
    private ParcelFileDescriptor in, out, err;

    RemoteProcess(Process process, IBinder client) {
        this.process = process;
        this.client = client;
        attachInterface(null, Codes.REMOTE_PROCESS);
        if (client != null) {
            try {
                client.linkToDeath(this, 0);
            } catch (Exception e) {
                process.destroy(); // client already dead
            }
        }
    }

    @Override
    public void binderDied() {
        process.destroy();
    }

    private static void pump(InputStream from, OutputStream to, String name) {
        Thread t = new Thread(() -> {
            byte[] buf = new byte[8192];
            try (InputStream i = from; OutputStream o = to) {
                int n;
                while ((n = i.read(buf)) > 0) {
                    o.write(buf, 0, n);
                    o.flush();
                }
            } catch (IOException ignored) {
                // either side closed
            }
        }, name);
        t.setDaemon(true);
        t.start();
    }

    /** The client's end of a pipe to the process's stdin. */
    private synchronized ParcelFileDescriptor outputStream() throws IOException {
        if (out == null) {
            ParcelFileDescriptor[] p = ParcelFileDescriptor.createPipe();
            pump(new ParcelFileDescriptor.AutoCloseInputStream(p[0]), process.getOutputStream(), "rp-stdin");
            out = p[1];
        }
        return out.dup();
    }

    private synchronized ParcelFileDescriptor inputStream(boolean stderr) throws IOException {
        ParcelFileDescriptor have = stderr ? err : in;
        if (have == null) {
            ParcelFileDescriptor[] p = ParcelFileDescriptor.createPipe();
            pump(stderr ? process.getErrorStream() : process.getInputStream(), new ParcelFileDescriptor.AutoCloseOutputStream(p[1]), stderr ? "rp-stderr" : "rp-stdout");
            have = p[0];
            if (stderr) err = have;
            else in = have;
        }
        return have.dup();
    }

    @Override
    protected boolean onTransact(int code, Parcel data, Parcel reply, int flags) throws android.os.RemoteException {
        if (code < Codes.RP_GET_OUTPUT_STREAM || code > Codes.RP_WAIT_FOR_TIMEOUT) return super.onTransact(code, data, reply, flags);
        data.enforceInterface(Codes.REMOTE_PROCESS);
        try {
            switch (code) {
                case Codes.RP_GET_OUTPUT_STREAM:
                    writePfd(reply, outputStream());
                    break;
                case Codes.RP_GET_INPUT_STREAM:
                    writePfd(reply, inputStream(false));
                    break;
                case Codes.RP_GET_ERROR_STREAM:
                    writePfd(reply, inputStream(true));
                    break;
                case Codes.RP_WAIT_FOR: {
                    int v = process.waitFor();
                    reply.writeNoException();
                    reply.writeInt(v);
                    break;
                }
                case Codes.RP_EXIT_VALUE: {
                    int v = process.exitValue();
                    reply.writeNoException();
                    reply.writeInt(v);
                    break;
                }
                case Codes.RP_DESTROY:
                    process.destroy();
                    reply.writeNoException();
                    break;
                case Codes.RP_ALIVE:
                    reply.writeNoException();
                    reply.writeInt(process.isAlive() ? 1 : 0);
                    break;
                case Codes.RP_WAIT_FOR_TIMEOUT: {
                    long timeout = data.readLong();
                    String unit = data.readString();
                    boolean done = process.waitFor(timeout, TimeUnit.valueOf(unit));
                    reply.writeNoException();
                    reply.writeInt(done ? 1 : 0);
                    break;
                }
                default:
                    return false;
            }
        } catch (InterruptedException e) {
            reply.writeException(new IllegalStateException("interrupted"));
        } catch (IOException e) {
            reply.writeException(new IllegalStateException(e.getMessage()));
        } catch (RuntimeException e) {
            reply.writeException(e);
        }
        return true;
    }

    private static void writePfd(Parcel reply, ParcelFileDescriptor pfd) {
        reply.writeNoException();
        reply.writeInt(1);
        pfd.writeToParcel(reply, Parcelable.PARCELABLE_WRITE_RETURN_VALUE);
    }
}
