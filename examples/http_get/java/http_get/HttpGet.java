// SPDX-License-Identifier: GPL-3.0-only
package http_get;

import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import picodroid.app.Application;
import picodroid.content.Context;
import picodroid.net.ConnectivityManager;
import picodroid.os.SystemClock;
import picodroid.util.Log;

/**
 * HTTP GET + POST demo.
 *
 * <p>Sim testing:
 *
 * <pre>
 *   # Terminal 1 — a tiny HTTP server that echoes GET/POST bodies.
 *   python3 -m http.server 8000
 *   # Terminal 2
 *   ./scripts/sim.sh --app http_get --board testbench_rp2350w
 * </pre>
 */
public class HttpGet extends Application {
  private static final String TAG = "HttpGet";

  /** How long to wait for the network before giving up (WiFi join + DHCP). */
  private static final int NETWORK_WAIT_MS = 30000;

  /**
   * Server base URL. The host is baked at build time (default loopback) — for hardware testing,
   * {@code PICODROID_NET_TEST_HOST=<ip> ./scripts/build-apk.sh --app http_get}.
   */
  private static final String BASE_URL = "http://" + NetTestConfig.HOST + ":8000/";

  @Override
  public void onCreate() {
    Log.i(TAG, "--- picodroid http demo ---");

    // On hardware the app starts before WiFi association and DHCP finish.
    // An app with an Activity registers a NetworkCallback and fetches in
    // onAvailable; this one has no Activity, so no event loop delivers
    // callbacks to it, and it asks ConnectivityManager until a network is up.
    ConnectivityManager cm = (ConnectivityManager) getSystemService(Context.CONNECTIVITY_SERVICE);
    int waited = 0;
    while (cm.getActiveNetwork() == null && waited < NETWORK_WAIT_MS) {
      SystemClock.sleep(500);
      waited += 500;
    }
    if (cm.getActiveNetwork() == null) {
      Log.i(TAG, "No network. Aborting.");
      return;
    }

    doGet();
    doPost();
    doHeaders();
  }

  private void doGet() {
    Log.i(TAG, "GET " + BASE_URL);
    HttpURLConnection c = null;
    try {
      c = (HttpURLConnection) new URL(BASE_URL).openConnection();
      c.connect();
      int code = c.getResponseCode();
      Log.i(TAG, "  status=" + code + " content-length=" + c.getContentLength());

      InputStream in = c.getInputStream();
      byte[] buf = new byte[128];
      int total = 0;
      int n;
      while ((n = in.read(buf)) > 0) {
        total += n;
      }
      Log.i(TAG, "  read " + total + " body bytes");
    } catch (IOException e) {
      // Expected when no HTTP server is listening at BASE_URL — see the
      // class javadoc for how to run one.
      Log.i(TAG, "  GET failed: " + e.getMessage());
    } finally {
      if (c != null) {
        c.disconnect();
      }
    }
  }

  private void doPost() {
    byte[] body = new byte[] {'h', 'e', 'l', 'l', 'o'};
    Log.i(TAG, "POST " + BASE_URL + " body=" + body.length + "B");
    HttpURLConnection c = null;
    try {
      c = (HttpURLConnection) new URL(BASE_URL).openConnection();
      c.setRequestMethod("POST");
      c.setDoOutput(true);
      c.setFixedLengthStreamingMode(body.length);
      c.connect();

      OutputStream out = c.getOutputStream();
      out.write(body);

      int code = c.getResponseCode();
      Log.i(TAG, "  status=" + code);
    } catch (IOException e) {
      Log.i(TAG, "  POST failed: " + e.getMessage());
    } finally {
      if (c != null) {
        c.disconnect();
      }
    }
  }

  /** Sends custom request headers and reads the response headers back. */
  private void doHeaders() {
    Log.i(TAG, "GET with headers " + BASE_URL);
    HttpURLConnection c = null;
    try {
      c = (HttpURLConnection) new URL(BASE_URL).openConnection();
      c.setRequestProperty("Accept", "text/html");
      c.setRequestProperty("X-Picodroid", "demo");
      // setRequestProperty replaces; addRequestProperty would send both.
      c.setRequestProperty("X-Picodroid", "demo2");
      Log.i(TAG, "  sent X-Picodroid=" + c.getRequestProperty("X-Picodroid"));

      int code = c.getResponseCode();
      Log.i(TAG, "  status=" + code + " message=" + c.getResponseMessage());
      Log.i(TAG, "  Content-Type=" + c.getHeaderField("Content-Type"));
      Log.i(TAG, "  Server=" + c.getHeaderField("Server"));
      Log.i(TAG, "  absent header=" + c.getHeaderField("X-Does-Not-Exist"));

      // Index 0 is the status line (null key); real headers start at 1.
      Log.i(TAG, "  [0] key=" + c.getHeaderFieldKey(0) + " value=" + c.getHeaderField(0));
      for (int i = 1; i <= 3; i++) {
        String key = c.getHeaderFieldKey(i);
        if (key == null) {
          break;
        }
        Log.i(TAG, "  [" + i + "] " + key + "=" + c.getHeaderField(i));
      }
    } catch (IOException e) {
      Log.i(TAG, "  header demo failed: " + e.getMessage());
    } finally {
      if (c != null) {
        c.disconnect();
      }
    }
  }
}
