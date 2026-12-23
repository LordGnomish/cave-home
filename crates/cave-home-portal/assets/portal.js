// SPDX-License-Identifier: Apache-2.0
//
// Keeps the page of the home up to date while it is open.
//
// The page works without this script: it shows the home as it was when it was
// loaded, and every button is a form that loads it again. The script saves
// that. It takes the changes from the home (src/live.rs says what is sent),
// sends the forms without leaving the page, and says when it cannot hear the
// home. All its texts are in the page.
//
// It is for Chrome 66, Firefox 58, Safari 12.1 (iOS 12.2) and later: the
// tablet on the wall is often one that gets no new browser any more. What only
// newer ones have is not used here, and tests/pages/browsers.rs sees to that.
// A browser that is older cannot read the script, or stops at its first line.
// The page is then the one without a script.
"use strict";

(() => {
  // Safari before 12.1 can read all of this, but it cannot end a request.
  if (!window.EventSource || !("signal" in Request.prototype)) return;

  const { body } = document;
  // A screen reader says what changes in these two. Only one can be seen.
  const notice = document.getElementById("notice");
  const spoken = document.getElementById("spoken");
  // How long the home may be silent, and how long a button or the stream may
  // take to be answered.
  const patience = Number(body.dataset.patience) * 1000;
  const inTime = 10000;

  // Asks the home for something, and waits so long at most. Returns the request,
  // and what ends it before that. Chrome before 72 and Firefox before 61 leave
  // the sign-in out if nobody tells them.
  const ask = (address, time, options) => {
    const control = new AbortController();
    const end = () => control.abort();
    const request = fetch(address, {
      credentials: "same-origin",
      signal: control.signal,
      ...options,
    });
    setTimeout(end, time);
    return [request, end];
  };

  // ---- tiles ----

  const places = (root) => [...root.querySelectorAll("[data-entity]")];

  // What a tile says, for somebody who does not see it. Nothing for one that
  // only measures: it would never stop.
  const saysOf = (place) => {
    const name = place.querySelector("h3");
    const status = place.querySelector(".status");
    const measures = place.querySelector("[data-measures]");
    return name && status && !measures ? `${name.textContent}: ${status.textContent}` : "";
  };

  // Chrome on Android and Safari before 15 do not know `preventScroll`. The
  // page goes back to where somebody is reading.
  const focus = (element) => {
    const { scrollX, scrollY } = window;
    element.focus({ preventScroll: true });
    scrollTo(scrollX, scrollY);
  };

  // Puts a new tile into its place. Whoever was on a button of the old one is
  // on the same button of the new one, or on the tile if that has none.
  const put = (place, tile) => {
    const buttons = () => [...place.querySelectorAll("button")];
    const captions = () => buttons().map((button) => button.textContent).join();
    const before = captions();
    const focused = buttons().indexOf(document.activeElement);
    place.textContent = "";
    place.appendChild(tile);
    if (captions() !== before) {
      // The device has done what it was asked for, or somebody was faster.
      settle(place);
      touch(place);
    }
    if (focused < 0) return;
    const button = buttons()[focused];
    if (!button) place.tabIndex = -1;
    focus(button || place);
  };

  // What has changed, by device, until it is said: a scene that switches eight
  // lamps is one sentence and not eight that cut each other off.
  const news = new Map();
  const say = (entity, text) => {
    if (news.size === 0) {
      setTimeout(() => {
        spoken.textContent = [...news.values()].join(". ");
        news.clear();
      }, 500);
    }
    news.set(entity, text);
  };

  // Devices the home speaks of and the page does not have, not even after it
  // was loaded again.
  const elsewhere = new Set();

  const change = (message) => {
    const { entity, html } = message;
    if (loading) loading.set(entity, message);
    const here = places(document).filter((place) => place.dataset.entity === entity);
    if (here.length === 0) {
      if (elsewhere.has(entity)) return;
      elsewhere.add(entity);
      load();
      return;
    }
    const template = document.createElement("template");
    template.innerHTML = html;
    const forms = [...template.content.querySelectorAll("form")];
    const actions = forms.map((form) => form.getAttribute("action"));
    for (const place of here) {
      // On a page a form also says where it comes back to.
      for (const [number, form] of forms.entries()) {
        form.setAttribute("action", `${actions[number]}#${place.id}`);
      }
      // Something has changed that the tile does not show. A new one would
      // take the press of a finger that is on its button.
      if (place.innerHTML === template.innerHTML) continue;
      const before = saysOf(place);
      put(place, template.content.cloneNode(true));
      const after = saysOf(place);
      if (after && after !== before) say(entity, after);
    }
  };

  // ---- the page once more ----

  // What came while the page was loading, or nothing if it is not.
  let loading;
  let again = false;
  // The next attempt, after one that has failed.
  let later;

  // Loads the page and takes over what is different: tile by tile, or all of
  // it if there are other devices or rooms. It may take as long as the hub
  // sends one: a large home on a phone at the edge of its network.
  const load = async () => {
    if (loading) {
      again = true;
      return;
    }
    clearTimeout(later);
    const meanwhile = new Map();
    loading = meanwhile;
    let done = false;
    try {
      const [request] = ask(location.pathname, 30000);
      const answer = await request;
      done = leave(answer);
      if (!done && answer.ok) {
        take(await answer.text());
        done = true;
      }
    } catch {
      // The home cannot be heard. If that lasts, the stream finds out as well.
    }
    loading = undefined;
    // The page may be older than these.
    for (const message of meanwhile.values()) change(message);
    if (again) {
      again = false;
      load();
    } else if (!done && stream) {
      // The stream may have come through it, and it does not say again what
      // the page has missed. Until then the page does not count as up to date.
      body.dataset.connection = "none";
      later = setTimeout(load, inTime);
    } else if (stream && stream.readyState === EventSource.OPEN) {
      body.dataset.connection = "open";
    }
  };

  // The files a page asks for. Their addresses are other ones after the home
  // was updated or got another colour.
  const files = (page) =>
    [...page.querySelectorAll("link[href], script[src]")].map(
      (file) => file.getAttribute("href") || file.getAttribute("src"),
    );

  const take = (html) => {
    const page = new DOMParser().parseFromString(html, "text/html");
    const known = files(document);
    if (!files(page).every((file) => known.includes(file))) {
      // Nobody loads the page on a wall by hand.
      location.reload();
      return;
    }
    const fresh = page.querySelector("main");
    const main = document.querySelector("main");
    if (!fresh) return;
    // Everything but the tiles.
    const frame = (root) => {
      const copy = root.cloneNode(true);
      for (const place of places(copy)) {
        place.textContent = "";
        place.removeAttribute("tabindex");
        place.removeAttribute("aria-busy");
      }
      return copy.innerHTML;
    };
    if (frame(main) === frame(fresh)) {
      const tiles = places(fresh);
      for (const [number, place] of places(main).entries()) {
        const tile = tiles[number];
        if (place.innerHTML !== tile.innerHTML) put(place, tile.firstElementChild);
      }
      return;
    }
    const { activeElement } = document;
    const place = activeElement && activeElement.closest("[data-entity]");
    main.replaceWith(fresh);
    // Every button may be somewhere else now.
    places(fresh).forEach(touch);
    const same = place && document.getElementById(place.id);
    const button = same && same.querySelector("button");
    if (button) focus(button);
  };

  // Somebody who has to sign in first is sent to that page, whatever was asked
  // for.
  const leave = (answer) => {
    if (!answer.redirected || new URL(answer.url).pathname === location.pathname) return false;
    location.assign(answer.url);
    return true;
  };

  // ---- notices ----

  let gone;
  const show = (text, seconds) => {
    clearTimeout(gone);
    notice.textContent = text;
    if (seconds) gone = setTimeout(() => show(""), seconds * 1000);
  };

  // What to say about a button. That the home cannot be heard is more
  // important, and says why the button did nothing.
  const tell = (text) => {
    if (body.dataset.connection !== "lost") show(text, 30);
  };

  // ---- buttons ----

  // The request of a press that is on its way, by place.
  const asked = new WeakMap();
  const settle = (place) => {
    asked.delete(place);
    place.removeAttribute("aria-busy");
  };

  // When the button of a place was pressed or became another one. A press
  // counts after half a second of rest: nobody has read a button that is
  // younger. The second tap of a double tap comes sooner, and so does a key
  // that is held down. By then the lamp may be on, and the button in the same
  // place would turn it off again.
  const touched = new WeakMap();
  const touch = (place) => touched.set(place, performance.now());
  const rests = (place) => !touched.has(place) || performance.now() - touched.get(place) >= 500;

  // A key that is held down is one press, however late it begins to repeat.
  document.addEventListener("keydown", (event) => {
    const { target } = event;
    if (event.repeat && event.key === "Enter" && target.closest("[data-entity]")) {
      event.preventDefault();
    }
  });

  document.addEventListener("submit", async (event) => {
    const form = event.target;
    const place = form.closest("[data-entity]");
    if (!place) return;
    const counts = rests(place) && !asked.has(place);
    touch(place);
    if (!counts) {
      event.preventDefault();
      return;
    }
    // Not `form.action`: that is the field with this name.
    const [request, end] = ask(form.getAttribute("action"), inTime, {
      method: "POST",
      body: new URLSearchParams(new FormData(form)),
    });
    // Not before the request: a browser that cannot make it sends the form.
    event.preventDefault();
    asked.set(place, request);
    place.setAttribute("aria-busy", "true");
    tell("");
    try {
      const answer = await request;
      if (leave(answer)) return;
      if (answer.ok) {
        // It is done, however long the page behind this answer takes.
        end();
        // Without a stream nobody else says what the button has done.
        if (!stream) load();
        return;
      }
      // The page about the problem says what to do.
      const page = new DOMParser().parseFromString(await answer.text(), "text/html");
      const what = page.querySelector("h1");
      const next = page.querySelector(".next");
      tell(what && next ? `${what.textContent}. ${next.textContent}` : body.dataset.failed);
    } catch {
      tell(body.dataset.failed);
      lose();
    } finally {
      // After the device has answered, this may be a newer one.
      if (asked.get(place) === request) settle(place);
    }
  });

  // ---- the connection to the home ----

  let stream;
  let heard = 0;
  let pause = 1000;
  let next;
  let worry;

  const connect = () => {
    clearTimeout(next);
    if (stream) stream.close();
    stream = new EventSource(body.dataset.events);
    const hear = (what) => (event) => {
      heard = Date.now();
      what(event);
    };
    heard = Date.now();
    stream.onopen = hear(() => {
      clearTimeout(worry);
      worry = undefined;
      pause = 1000;
      if (body.dataset.connection === "lost") show(body.dataset.back, 6);
      body.dataset.connection = "open";
      // Something may have changed since the page was loaded.
      load();
    });
    stream.onmessage = hear((event) => change(JSON.parse(event.data)));
    stream.addEventListener("here", hear(() => {}));
    stream.addEventListener("home", hear(() => {
      elsewhere.clear();
      load();
    }));
    stream.onerror = lose;
  };

  // The stream has ended, or was silent for too long. The pauses between two
  // attempts grow up to ten seconds.
  const lose = () => {
    if (stream) stream.close();
    stream = undefined;
    clearTimeout(next);
    // A page that nobody sees waits until somebody does. The home has room for
    // five open pages of one browser, and one more ends the oldest: six that
    // come back at once would take each other's place for ever.
    if (document.visibilityState === "hidden") return;
    next = setTimeout(connect, pause);
    pause = Math.min(pause * 2, 10000);
    // A phone that wakes up is back in a moment, and nobody has to read that.
    if (!worry) {
      worry = setTimeout(() => {
        body.dataset.connection = "lost";
        show(body.dataset.lost);
      }, 3000);
    }
    // If somebody has to sign in again, this is where the page notices.
    load();
  };

  const check = () => {
    if (!stream) return;
    // Until the stream is there, this is an answer like any other.
    const limit = stream.readyState === EventSource.OPEN ? patience : inTime;
    if (Date.now() - heard > limit) lose();
  };

  // The page is seen again, or the phone has another network: no pause now.
  const hurry = () => {
    if (document.visibilityState === "hidden") return;
    check();
    if (!stream) {
      pause = 1000;
      connect();
    }
  };

  setInterval(check, 5000);
  document.addEventListener("visibilitychange", hurry);
  addEventListener("online", hurry);
  // A page that somebody comes back to is as it was, without its stream.
  addEventListener("pagehide", () => {
    clearTimeout(next);
    if (stream) stream.close();
    stream = undefined;
  });
  addEventListener("pageshow", (event) => {
    if (event.persisted) hurry();
  });
  connect();
})();
