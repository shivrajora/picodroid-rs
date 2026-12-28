// SPDX-License-Identifier: GPL-3.0-only
package claudeusage.ui;

import claudeusage.data.LinkState;
import claudeusage.data.UsageData;
import claudeusage.data.UsageRepository;
import claudeusage.data.UsageSnapshot;
import java.util.concurrent.ScheduledExecutorService;
import java.util.concurrent.ScheduledFuture;
import java.util.concurrent.TimeUnit;
import picodroid.concurrent.AppExecutors;
import picodroid.lifecycle.LiveData;
import picodroid.lifecycle.MediatorLiveData;
import picodroid.lifecycle.ViewModel;
import picodroid.os.SystemClock;

/**
 * What the screens show, shared by the Activity and its pages. It owns the data source, the {@link
 * UsageRepository}, and turns what that publishes into one immutable {@link UsageUiState} that the
 * Activity observes for the chrome and each page for itself; nobody sets anything on it. The
 * buttons' requests go back through it.
 *
 * <p>The UI's timing lives here too. Part of what is shown moves with the clock and not with the
 * data: the header's time, the countdowns, numbers going stale. The minute comes from the framework
 * — the Activity hears {@code Intent.ACTION_TIME_TICK} (and a clock or zone set) and calls {@link
 * #clockChanged} — so the data screens cost nothing between minutes. Only the status screen's
 * countdown, which moves every second, runs a once-a-second task, and only while it is the one
 * being painted.
 */
public final class UsageViewModel extends ViewModel {
  private static final int TICK_MS = 1000;

  private final UsageRepository repository = UsageRepository.getInstance();
  private final ScheduledExecutorService scheduler = AppExecutors.mainScheduledExecutor();
  private final State state = new State();

  LiveData<UsageUiState> state() {
    return state;
  }

  /** X: fetch now rather than at the next poll. */
  void refreshNow() {
    repository.refreshNow();
  }

  /** X held: look for the bridge on the LAN again, then fetch. */
  void rediscover() {
    repository.rediscover();
  }

  /** The minute changed, or the clock or zone was set: re-derive what the screens show. */
  void clockChanged() {
    state.onTick();
  }

  @Override
  protected void onCleared() {
    scheduler.shutdownNow();
  }

  /**
   * The published state: a {@link MediatorLiveData} over the repository's data, re-derived by the
   * clock for as long as it is observed. The mediator plugs the source in while there is an
   * observer and unplugs it after, as Android's does.
   */
  private final class State extends MediatorLiveData<UsageUiState> {
    private ScheduledFuture<?> ticking;

    private boolean active;

    State() {
      addSource(repository.data(), this::derive);
    }

    @Override
    protected void onActive() {
      active = true;
      super.onActive();
      onTick();
    }

    @Override
    protected void onInactive() {
      active = false;
      super.onInactive();
      setCounting(false);
    }

    void onTick() {
      derive(repository.data().getValue());
    }

    /** The once-a-second task, kept only while the status screen's countdown is showing. */
    private void setCounting(boolean on) {
      if (on && active && ticking == null) {
        ticking =
            scheduler.scheduleAtFixedRate(this::onTick, TICK_MS, TICK_MS, TimeUnit.MILLISECONDS);
      } else if (!on && ticking != null) {
        ticking.cancel(false);
        ticking = null;
      }
    }

    private void derive(UsageData data) {
      UsageSnapshot snapshot = data.snapshot;
      long elapsed = SystemClock.elapsedRealtime();

      boolean fresh = data.isFresh(elapsed);
      LinkState link = data.stateAt(elapsed);
      boolean syncing = data.syncingAt(elapsed);
      long minute = System.currentTimeMillis() / 60_000L;
      long since = data.sinceLastGoodMs(elapsed);
      long staleMinutes = since < 0 ? -1 : since / 60_000L;
      // The countdown is on the status screen alone; counting it under the data screens would
      // publish a state a second that they paint the same.
      boolean counting = snapshot == null || !snapshot.hasLimits();
      int retrySeconds = counting ? data.secondsToNextAttempt(elapsed) : 0;
      setCounting(counting);

      UsageUiState shown = getValue();
      if (shown != null
          && shown.shows(
              snapshot,
              fresh,
              link,
              data.err,
              syncing,
              minute,
              data.lastGoodWallMs,
              staleMinutes,
              data.address,
              retrySeconds,
              data.trend)) {
        return;
      }
      setValue(
          new UsageUiState(
              snapshot,
              fresh,
              link,
              data.err,
              syncing,
              minute,
              data.lastGoodWallMs,
              staleMinutes,
              data.address,
              retrySeconds,
              data.trend));
    }
  }
}
