// SPDX-License-Identifier: GPL-3.0-only
package java.io;

public class File {
  private String path;

  public File(String path) {
    if (path == null) {
      throw new NullPointerException();
    }
    this.path = path;
  }

  /** {@code child} under {@code parent}; a null parent leaves {@code child} as it is. */
  public File(String parent, String child) {
    this(join(parent, child));
  }

  /** {@code child} under {@code parent}, as in {@code new File(getFilesDir(), "notes.txt")}. */
  public File(File parent, String child) {
    this(join(parent == null ? null : parent.path, child));
  }

  private static String join(String parent, String child) {
    if (parent == null) {
      return child;
    }
    boolean slash = child.startsWith("/");
    if (parent.endsWith("/")) {
      return parent + (slash ? child.substring(1) : child);
    }
    return slash ? parent + child : parent + "/" + child;
  }

  public String getPath() {
    return path;
  }

  /** The path with a leading {@code /}; LittleFS has a single root, so no cwd is involved. */
  public String getAbsolutePath() {
    return path.startsWith("/") ? path : "/" + path;
  }

  /** The last path segment. */
  public String getName() {
    int i = path.lastIndexOf('/');
    return i < 0 ? path : path.substring(i + 1);
  }

  /**
   * Parent path, or {@code null} when there is none ({@code "x"}); the parent of {@code "/x"} is
   * {@code "/"}.
   */
  public String getParent() {
    int i = path.lastIndexOf('/');
    if (i < 0) {
      return null;
    }
    return i == 0 ? "/" : path.substring(0, i);
  }

  public File getParentFile() {
    String p = getParent();
    return p == null ? null : new File(p);
  }

  /**
   * Creates this directory and any missing ancestors. Android semantics: {@code true} only if a
   * directory was created; {@code false} when it already existed or a step failed.
   */
  public boolean mkdirs() {
    if (exists()) {
      return false;
    }
    int from = path.startsWith("/") ? 1 : 0;
    while (true) {
      int i = path.indexOf('/', from);
      if (i < 0) {
        break;
      }
      if (i > from) {
        File step = new File(path.substring(0, i));
        if (!step.isDirectory() && !step.mkdir()) {
          return false;
        }
      }
      from = i + 1;
    }
    return mkdir();
  }

  /**
   * The names of the entries in this directory, in the filesystem's order, or {@code null} when
   * this path is not a directory.
   */
  public native String[] list();

  /** {@link #list()} as {@code File}s under this path, or {@code null} for a non-directory. */
  public File[] listFiles() {
    String[] names = list();
    if (names == null) {
      return null;
    }
    File[] out = new File[names.length];
    String base = path.endsWith("/") ? path : path + "/";
    for (int i = 0; i < names.length; i++) {
      out[i] = new File(base + names[i]);
    }
    return out;
  }

  /**
   * Creates an empty file; {@code false} when the path already exists. Throws when the file cannot
   * be created: a path that leaves this app's directory, a full volume, an I/O error.
   */
  public native boolean createNewFile() throws IOException;

  public native boolean exists();

  public native boolean isFile();

  public native boolean isDirectory();

  public native long length();

  public native boolean delete();

  public native boolean mkdir();

  public native boolean renameTo(File dest);

  /** The path, as {@link #getPath()}. */
  @Override
  public String toString() {
    return path;
  }
}
