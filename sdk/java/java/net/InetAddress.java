// SPDX-License-Identifier: GPL-3.0-only
package java.net;

/** Mirrors {@code java.net.InetAddress}, IPv4 only. */
public class InetAddress {
  // Packed IPv4 (host byte order: MSB = first octet). The natives read it at field slot 0.
  private int address;

  /** The name this was resolved from, or null. */
  private String hostName;

  /**
   * The framework's way in, for an address a native packed. Like {@link #getRawAddress}, an app
   * cannot reach it: apps compile against the JDK's class, which has neither.
   */
  public InetAddress(int address) {
    this.address = address;
  }

  /**
   * The address whose four octets are {@code addr}, in network order.
   *
   * @throws UnknownHostException if {@code addr} is not four bytes long (IPv4 only)
   */
  public static InetAddress getByAddress(byte[] addr) throws UnknownHostException {
    if (addr == null || addr.length != 4) {
      throw new UnknownHostException("addr is of illegal length");
    }
    return new InetAddress(
        ((addr[0] & 0xFF) << 24)
            | ((addr[1] & 0xFF) << 16)
            | ((addr[2] & 0xFF) << 8)
            | (addr[3] & 0xFF));
  }

  /** The four octets, in network order. */
  public byte[] getAddress() {
    return new byte[] {
      (byte) (address >>> 24), (byte) (address >>> 16), (byte) (address >>> 8), (byte) address
    };
  }

  /**
   * Resolve a hostname (or dotted-quad literal, which never hits the network) to an address.
   *
   * @throws UnknownHostException if the host cannot be resolved
   */
  public static InetAddress getByName(String host) throws UnknownHostException {
    InetAddress a = new InetAddress(nativeResolve(host));
    a.hostName = host;
    return a;
  }

  private static native int nativeResolve(String host) throws UnknownHostException;

  /** The name this address was looked up by, or its text form: there is no reverse lookup. */
  public String getHostName() {
    return hostName == null ? getHostAddress() : hostName;
  }

  /** The address packed into an int, for the framework's natives. */
  public int getRawAddress() {
    return address;
  }

  /** Return a dotted-decimal string ("a.b.c.d"). */
  public native String getHostAddress();

  @Override
  public boolean equals(Object o) {
    return o instanceof InetAddress && ((InetAddress) o).address == address;
  }

  @Override
  public int hashCode() {
    return address;
  }

  /** {@code name/a.b.c.d}, the name empty when the address was not looked up by one. */
  @Override
  public String toString() {
    return (hostName == null ? "" : hostName) + "/" + getHostAddress();
  }
}
