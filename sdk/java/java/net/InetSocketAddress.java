// SPDX-License-Identifier: GPL-3.0-only
package java.net;

/**
 * Mirrors {@code java.net.InetSocketAddress}: an address and a port. The host-name constructor
 * resolves the name; when it cannot, the address is unresolved and {@link Socket#connect} throws
 * {@link UnknownHostException}.
 */
public class InetSocketAddress extends SocketAddress {
  private final InetAddress addr;
  private final String hostname;
  private final int port;

  public InetSocketAddress(InetAddress addr, int port) {
    this(addr, addr.getHostName(), port);
  }

  public InetSocketAddress(String hostname, int port) {
    this(resolve(hostname), hostname, port);
  }

  private InetSocketAddress(InetAddress addr, String hostname, int port) {
    if (port < 0 || port > 0xFFFF) {
      throw new IllegalArgumentException("port out of range:" + port);
    }
    this.addr = addr;
    this.hostname = hostname;
    this.port = port;
  }

  private static InetAddress resolve(String hostname) {
    if (hostname == null) {
      throw new IllegalArgumentException("hostname can't be null");
    }
    try {
      return InetAddress.getByName(hostname);
    } catch (UnknownHostException e) {
      return null;
    }
  }

  /** The address, or null when the name did not resolve. */
  public final InetAddress getAddress() {
    return addr;
  }

  public final String getHostName() {
    return hostname;
  }

  public final int getPort() {
    return port;
  }

  public final boolean isUnresolved() {
    return addr == null;
  }

  @Override
  public String toString() {
    return (addr == null ? hostname : addr.toString()) + ":" + port;
  }
}
