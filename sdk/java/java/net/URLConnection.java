// SPDX-License-Identifier: GPL-3.0-only
package java.net;

import java.io.IOException;

/**
 * Mirrors {@code java.net.URLConnection}: what {@link URL#openConnection()} returns. Every one is
 * an {@link HttpURLConnection}, so the usual cast works and the members declared there also answer
 * through this type.
 */
public abstract class URLConnection {
  protected URL url;

  protected URLConnection(URL url) {
    this.url = url;
  }

  public URL getURL() {
    return url;
  }

  public abstract void connect() throws IOException;
}
