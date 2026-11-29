package dev.rhizome.client;

import java.io.IOException;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;

/**
 * Splits a byte stream of length-delimited protobuf messages (varint length prefix, as
 * {@code writeDelimitedTo}) into the messages' bytes, whatever the chunk boundaries. Used for
 * {@code perf.stream}, whose download stream is a sequence of delimited PerfSnapshot messages.
 * Pure Java (host-testable).
 */
public final class DelimitedReader {
    /** Largest message accepted (a frame cannot carry more anyway). */
    public static final int MAX_MESSAGE = FrameChannel.MAX_FRAME;

    private byte[] buf = new byte[4096];
    private int len;

    /** Appends {@code data} and returns every message that is now complete, in order. */
    public List<byte[]> feed(byte[] data) throws IOException {
        if (len + data.length > buf.length) {
            buf = Arrays.copyOf(buf, Math.max(buf.length * 2, len + data.length));
        }
        System.arraycopy(data, 0, buf, len, data.length);
        len += data.length;
        List<byte[]> out = new ArrayList<>();
        int pos = 0;
        while (pos < len) {
            long size = 0;
            int shift = 0;
            int p = pos;
            boolean complete = false;
            while (p < len) {
                int b = buf[p++] & 0xff;
                size |= (long) (b & 0x7f) << shift;
                if ((b & 0x80) == 0) {
                    complete = true;
                    break;
                }
                shift += 7;
                if (shift > 28) throw new IOException("malformed length prefix");
            }
            if (!complete) break; // the prefix continues in the next chunk
            if (size > MAX_MESSAGE) throw new IOException("delimited message of " + size + " bytes is too large");
            if (len - p < size) break; // the body continues in the next chunk
            out.add(Arrays.copyOfRange(buf, p, p + (int) size));
            pos = p + (int) size;
        }
        if (pos > 0) {
            System.arraycopy(buf, pos, buf, 0, len - pos);
            len -= pos;
        }
        return out;
    }

    /** Bytes received that do not form a complete message yet. */
    public int pending() {
        return len;
    }
}
