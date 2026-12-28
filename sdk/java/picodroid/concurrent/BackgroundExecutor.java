// SPDX-License-Identifier: GPL-3.0-only
package picodroid.concurrent;

import java.util.concurrent.Executor;

final class BackgroundExecutor implements Executor {
  @Override
  public native void execute(Runnable command);
}
