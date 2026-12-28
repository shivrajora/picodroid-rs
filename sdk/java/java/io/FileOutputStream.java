// SPDX-License-Identifier: GPL-3.0-only
package java.io;

/**
 * Writes to a file in this app's private storage. A {@link java.io.OutputStream}, so it wraps in an
 * {@code OutputStreamWriter} / {@code PrintWriter} as on Android. Each {@code write} is a
 * standalone native call that throws {@link IOException} when the bytes cannot be stored — the
 * volume is full, the app is over its storage cap, or the path was refused.
 *
 * <p>Field order is addressed by slot from native code ({@code native_handler/io}): keep {@code
 * path} first and {@code pos} second.
 */
public class FileOutputStream extends OutputStream {
  private String path;
  private long pos;

  public FileOutputStream(File f) throws FileNotFoundException {
    this(f.getPath(), false);
  }

  public FileOutputStream(File f, boolean append) throws FileNotFoundException {
    this(f.getPath(), append);
  }

  public FileOutputStream(String path) throws FileNotFoundException {
    this(path, false);
  }

  /**
   * Opens {@code path}, creating it when absent, empty unless {@code append}.
   *
   * @throws FileNotFoundException if the path is a directory, leaves this app's storage, or cannot
   *     be created (a missing parent, a full volume)
   */
  public FileOutputStream(String path, boolean append) throws FileNotFoundException {
    this.path = path;
    this.pos = initStream(path, append);
    if (pos < 0) {
      throw new FileNotFoundException(path + ": open failed");
    }
  }

  // Creates the file, or truncates it when append=false; where writing starts, -1 on failure.
  private static native long initStream(String path, boolean append);

  @Override
  public native void write(byte[] buf, int off, int len) throws IOException;

  @Override
  public void write(byte[] buf) throws IOException {
    write(buf, 0, buf.length);
  }

  @Override
  public void write(int b) throws IOException {
    byte[] one = new byte[1];
    one[0] = (byte) b;
    write(one, 0, 1);
  }

  @Override
  public native void flush();

  @Override
  public void close() {
    // No native handle to release — each write() is standalone.
  }
}
