// SPDX-License-Identifier: GPL-3.0-only
package java.net;

import java.io.IOException;
import javax.net.ssl.HttpsURLConnection;

/**
 * Mirrors {@code java.net.URL} for {@code http} and {@code https}: {@code
 * scheme://host[:port][/path][?query][#ref]}. Host names and dotted-quad IPv4 literals are both
 * allowed; the name is resolved later, at connect time. No user info and no relative URLs.
 */
public final class URL {
  private final String protocol;
  private final String host;

  /** -1 when the URL names none. */
  private final int port;

  /** The path and the query; empty when the URL ends at its authority. */
  private final String file;

  private final String ref;

  /**
   * @throws MalformedURLException if {@code spec} has no {@code http} or {@code https} scheme, no
   *     host, or a port that is not a number up to 65535
   */
  public URL(String spec) throws MalformedURLException {
    int schemeEnd = spec == null ? -1 : spec.indexOf("://");
    if (schemeEnd <= 0) {
      throw new MalformedURLException("no protocol: " + spec);
    }
    this.protocol = spec.substring(0, schemeEnd).toLowerCase();
    if (!protocol.equals("http") && !protocol.equals("https")) {
      throw new MalformedURLException("unknown protocol: " + protocol);
    }

    int hash = spec.indexOf('#');
    this.ref = hash < 0 ? null : spec.substring(hash + 1);
    int end = hash < 0 ? spec.length() : hash;
    int hostStart = schemeEnd + 3;
    int fileStart = hostStart;
    while (fileStart < end && spec.charAt(fileStart) != '/' && spec.charAt(fileStart) != '?') {
      fileStart++;
    }
    this.file = spec.substring(fileStart, end);

    String authority = spec.substring(hostStart, fileStart);
    int colon = authority.indexOf(':');
    this.host = colon < 0 ? authority : authority.substring(0, colon);
    if (host.isEmpty()) {
      throw new MalformedURLException("no host: " + spec);
    }
    this.port = colon < 0 ? -1 : parsePort(authority.substring(colon + 1));
  }

  /** The port as a number; -1, "none", for the empty string a lone colon leaves. */
  private static int parsePort(String s) throws MalformedURLException {
    if (s.isEmpty()) {
      return -1;
    }
    int port = 0;
    for (int i = 0; i < s.length(); i++) {
      int digit = s.charAt(i) - '0';
      port = port * 10 + digit;
      if (digit < 0 || digit > 9 || port > 0xFFFF) {
        throw new MalformedURLException("Invalid port number :" + s);
      }
    }
    return port;
  }

  public String getProtocol() {
    return protocol;
  }

  public String getHost() {
    return host;
  }

  /** The port the URL names, or -1 when it names none (see {@link #getDefaultPort()}). */
  public int getPort() {
    return port;
  }

  /** 443 for {@code https}, 80 for {@code http}. */
  public int getDefaultPort() {
    return protocol.equals("https") ? 443 : 80;
  }

  /** The path and the query: what a request line carries. Empty when the URL has neither. */
  public String getFile() {
    return file;
  }

  public String getPath() {
    int q = file.indexOf('?');
    return q < 0 ? file : file.substring(0, q);
  }

  /** The part after {@code ?}, or null when there is none. */
  public String getQuery() {
    int q = file.indexOf('?');
    return q < 0 ? null : file.substring(q + 1);
  }

  /** The part after {@code #}, or null when there is none. */
  public String getRef() {
    return ref;
  }

  /**
   * Open a connection to this URL: an {@link HttpURLConnection}, or for {@code https} an {@link
   * HttpsURLConnection}. Nothing is sent until {@code connect()}.
   */
  public URLConnection openConnection() throws IOException {
    if (protocol.equals("https")) {
      return new HttpsURLConnection(this);
    }
    return new HttpURLConnection(this);
  }

  @Override
  public String toString() {
    return protocol
        + "://"
        + host
        + (port < 0 ? "" : ":" + port)
        + file
        + (ref == null ? "" : "#" + ref);
  }
}
