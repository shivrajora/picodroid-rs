// SPDX-License-Identifier: GPL-3.0-only
package java.net;

import java.io.Closeable;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;

/** Mirrors {@code java.net.Socket}: a TCP client socket, read and written through its streams. */
public class Socket implements Closeable {
  // The natives read this at field slot 0 (net/fields.rs): declare nothing above it.
  private int handle;

  private int soTimeout;

  /**
   * An unconnected socket, for {@link #connect(SocketAddress, int)}.
   *
   * <p>Like {@code java.net.Socket()}, this constructor declares no checked exceptions; under
   * resource exhaustion it can still fail with a runtime-delivered IOException.
   */
  public Socket() {
    this.handle = nativeCreate();
  }

  /** A socket connected to {@code host:port}; throws as {@link #connect(SocketAddress, int)}. */
  public Socket(String host, int port) throws UnknownHostException, IOException {
    this(InetAddress.getByName(host), port);
  }

  /** A socket connected to {@code address:port}; throws as {@link #connect(SocketAddress, int)}. */
  public Socket(InetAddress address, int port) throws IOException {
    this();
    connect(new InetSocketAddress(address, port));
  }

  /** Connects with no timeout of its own: the network stack's own retries bound the wait. */
  public void connect(SocketAddress endpoint) throws IOException {
    connect(endpoint, 0);
  }

  /**
   * Connects to {@code endpoint}, waiting at most {@code timeout} milliseconds (0 = as {@link
   * #connect(SocketAddress)}). A socket whose connect failed is closed, as in Java.
   *
   * @throws ConnectException if the peer actively refused the connection
   * @throws SocketTimeoutException if the attempt timed out (unreachable hosts surface here too)
   * @throws UnknownHostException if the endpoint's name did not resolve
   * @throws IOException for any other failure; the message carries the stack error code
   */
  public void connect(SocketAddress endpoint, int timeout) throws IOException {
    if (timeout < 0) {
      throw new IllegalArgumentException("connect: timeout can't be negative");
    }
    if (!(endpoint instanceof InetSocketAddress)) {
      throw new IllegalArgumentException("Unsupported address type");
    }
    InetSocketAddress to = (InetSocketAddress) endpoint;
    try {
      if (to.isUnresolved()) {
        throw new UnknownHostException(to.getHostName());
      }
      // The stack's connect waits as long as its receive timeout says.
      nativeSetTimeout(timeout);
      nativeConnect(to.getAddress().getRawAddress(), to.getPort());
      nativeSetTimeout(soTimeout);
    } catch (IOException e) {
      close();
      throw e;
    }
  }

  /**
   * How long a read may block, in milliseconds (0 = forever): one still waiting then throws {@link
   * SocketTimeoutException}.
   */
  public void setSoTimeout(int timeout) throws SocketException {
    if (timeout < 0) {
      throw new IllegalArgumentException("timeout can't be negative");
    }
    soTimeout = timeout;
    nativeSetTimeout(timeout);
  }

  public int getSoTimeout() throws SocketException {
    return soTimeout;
  }

  /**
   * Reads what the peer sends: wrap it in an {@code InputStreamReader} and {@code BufferedReader}
   * to read lines. A new wrapper each call; all share this socket, and closing any one closes it.
   */
  public InputStream getInputStream() throws IOException {
    return new SocketInputStream(this);
  }

  /**
   * Writes to the peer: wrap it in a {@code PrintWriter} to write lines. A new wrapper each call;
   * all share this socket, and closing any one closes it.
   */
  public OutputStream getOutputStream() throws IOException {
    return new SocketOutputStream(this);
  }

  @Override
  public native void close();

  /** Sends up to 256 bytes; how many were taken. */
  native int send(byte[] data, int offset, int len) throws IOException;

  /** Receives, blocking; -1 only at the peer's orderly end of stream, never for an error. */
  native int recv(byte[] buf, int offset, int len) throws IOException;

  /** {@code addr} is an IPv4 address packed as {@link InetAddress#getRawAddress} packs it. */
  private native void nativeConnect(int addr, int port) throws IOException;

  private native void nativeSetTimeout(int millis);

  private static native int nativeCreate();
}
