package io.github.ruchitdonga.swift;

import android.content.ContentResolver;
import android.database.Cursor;
import android.net.Uri;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.MediaStore;
import android.provider.OpenableColumns;
import java.io.ByteArrayInputStream;
import java.io.FileNotFoundException;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

/** Files other apps let us read. */
final class Files {
    private Files() {}

    static final class Picked implements Transfer.Source {
        final Uri uri;
        private final ContentResolver from;
        private final String name;
        private final long size, time;

        private Picked(ContentResolver from, Uri uri, String name, long size, long time) {
            this.from = from;
            this.uri = uri;
            this.name = name;
            this.size = size;
            this.time = time;
        }

        @Override
        public String name() {
            return name;
        }

        @Override
        public long size() {
            return size;
        }

        @Override
        public long time() {
            return time;
        }

        @Override
        public InputStream open() throws IOException {
            return Files.open(from, uri);
        }
    }

    private static InputStream open(ContentResolver from, Uri uri) throws IOException {
        ParcelFileDescriptor f;
        try {
            f = from.openFileDescriptor(uri, "r");
        } catch (RuntimeException e) {
            // The app that has it crashed, or takes it back.
            throw new IOException(e);
        }
        if (f == null) throw new FileNotFoundException();
        return new ParcelFileDescriptor.AutoCloseInputStream(f);
    }

    /** Slow (the file may still be in the cloud); an exception when it can't be read. */
    static Picked look(ContentResolver from, Uri uri) throws IOException {
        // Never our own private files, where the secrets are.
        if (!ContentResolver.SCHEME_CONTENT.equals(uri.getScheme())) throw new FileNotFoundException();
        String name = null;
        long time = 0;
        try (Cursor c = from.query(uri, null, null, null, null)) {
            if (c != null && c.moveToFirst()) {
                int i = c.getColumnIndex(OpenableColumns.DISPLAY_NAME);
                if (i >= 0) name = c.getString(i);
                i = c.getColumnIndex(DocumentsContract.Document.COLUMN_LAST_MODIFIED);
                if (i >= 0) time = c.getLong(i) / 1000;
                i = c.getColumnIndex(MediaStore.MediaColumns.DATE_MODIFIED);
                if (time == 0 && i >= 0) time = c.getLong(i);
            }
        } catch (RuntimeException e) {
            // Then without its name.
        }
        String type = null;
        if (name == null || name.isEmpty()) {
            name = uri.getLastPathSegment();
            name = name == null ? "File" : name.substring(name.lastIndexOf('/') + 1);
        }
        if (name.indexOf('.') < 0) {
            try {
                type = from.getType(uri);
            } catch (RuntimeException e) {
                // No type, no ending.
            }
            String ext = android.webkit.MimeTypeMap.getSingleton().getExtensionFromMimeType(type);
            if (ext != null) name += "." + ext;
        }
        // The size it says may be wrong (photos without their place, for
        // example): what counts is what comes out.
        long size = -1;
        try (ParcelFileDescriptor f = from.openFileDescriptor(uri, "r")) {
            if (f != null) size = f.getStatSize();
        } catch (RuntimeException e) {
            throw new IOException(e);
        }
        if (size < 0) {
            size = 0;
            byte[] b = new byte[64 * 1024];
            try (InputStream in = open(from, uri)) {
                for (int n; (n = in.read(b)) > 0; ) size += n;
            }
        }
        return new Picked(from, uri, name, size, time);
    }

    /** A link or a text somebody shares. */
    static Transfer.Source text(String s) {
        byte[] b = s.getBytes(StandardCharsets.UTF_8);
        return new Transfer.Source() {
            @Override
            public String name() {
                return "Shared text.txt";
            }

            @Override
            public long size() {
                return b.length;
            }

            @Override
            public long time() {
                return System.currentTimeMillis() / 1000;
            }

            @Override
            public InputStream open() {
                return new ByteArrayInputStream(b);
            }
        };
    }

    static String size(long n) {
        if (n < 1024) return n + (n == 1 ? " byte" : " bytes");
        double v = n;
        String[] u = {"KB", "MB", "GB", "TB"};
        int i = -1;
        while (v >= 1024 && i < 3) {
            v /= 1024;
            i++;
        }
        return String.format(java.util.Locale.ROOT, v < 100 ? "%.1f %s" : "%.0f %s", v, u[i]);
    }

    static String count(int n) {
        return n == 1 ? "1 file" : n + " files";
    }
}
