// SPDX-License-Identifier: Apache-2.0
//
// Keeps the page of the home up to date while it is open.
//
// The page works without this script: it shows the home as it was when it was
// loaded, and every button is a form that loads it again. The script saves
// that. It takes the changes from the home (src/live.rs says what is sent),
// sends the forms without leaving the page, and says when it cannot hear the
// home. All its texts are in the page.
"use strict";

(() => {
  const { body } = document;
  // A screen reader says what changes in these two. Only one can be seen.
  const notice = document.getElementById("notice");
  const spoken = document.getElementById("spoken");
  // How long the home may be silent, and how long an answer may take.
  const patience = Number(body.dataset.patience) * 1000;
  const inTime = () => AbortSignal.timeout(10000);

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

  // Puts a new tile into its place. Whoever was on a button of the old one is
  // on the same button of the new one, or on the tile if that has none.
  const put = (place, tile) => {
    const buttons = () => [...place.querySelectorAll("button")];
    const focused = buttons().indexOf(document.activeElement);
    place.replaceChildren(tile);
    if (focused < 0) return;
    const button = buttons()[focused];
    if (!button) place.tabIndex = -1;
    (button ?? place).focus({ preventScroll: true });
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
    loading?.set(entity, message);
    const here = places(document).filter((place) => place.dataset.entity === entity);
    if (here.length === 0) {
      if (elsewhere.has(entity)) return;
      elsewhere.add(entity);
      load();
      return;
    }
    const template = document.createElement("template");
    template.innerHTML = html;
    for (const place of here) {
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

  // Loads the page and takes over what is different: tile by tile, or all of
  // it if there are other devices or rooms.
  const load = async () => {
    if (loading) {
      again = true;
      return;
    }
    const meanwhile = new Map();
    loading = meanwhile;
    try {
      const answer = await fetch(location.pathname, { signal: inTime() });
      if (!leave(answer) && answer.ok) take(await answer.text());
    } catch {
      // The home cannot be heard. The stream finds out as well, and says so.
    }
    loading = undefined;
    // The page may be older than these.
    for (const message of meanwhile.values()) change(message);
    if (again) {
      again = false;
      load();
    }
  };

  // The files a page asks for. Their addresses are other ones after the home
  // was updated or got another colour.
  const files = (page) =>
    [...page.querySelectorAll("link[href], script[src]")].map(
      (file) => file.getAttribute("href") ?? file.getAttribute("src"),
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
        place.replaceChildren();
        place.removeAttribute("tabindex");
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
    const place = document.activeElement?.closest("[data-entity]");
    main.replaceWith(fresh);
    if (place) {
      const same = document.getElementById(place.id);
      same?.querySelector("button")?.focus({ preventScroll: true });
    }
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

  document.addEventListener("submit", async (event) => {
    const form = event.target;
    if (!form.closest("[data-entity]")) return;
    event.preventDefault();
    if (form.ariaBusy === "true") return;
    form.ariaBusy = "true";
    tell("");
    try {
      // Not `form.action`: that is the field with this name.
      const answer = await fetch(form.getAttribute("action"), {
        method: "POST",
        body: new URLSearchParams(new FormData(form)),
        signal: inTime(),
      });
      const html = await answer.text();
      if (leave(answer)) return;
      if (!answer.ok) {
        // The page about the problem says what to do.
        const page = new DOMParser().parseFromString(html, "text/html");
        const what = page.querySelector("h1")?.textContent;
        const next = page.querySelector(".next")?.textContent;
        tell(what && next ? `${what}. ${next}` : body.dataset.failed);
      } else if (!stream) {
        // Nobody else would say what the button has done.
        take(html);
      }
    } catch {
      tell(body.dataset.failed);
      lose();
    } finally {
      form.ariaBusy = null;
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
    stream?.close();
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
    stream?.close();
    stream = undefined;
    clearTimeout(next);
    next = setTimeout(connect, pause);
    pause = Math.min(pause * 2, 10000);
    // A phone that wakes up is back in a moment, and nobody has to read that.
    worry ??= setTimeout(() => {
      body.dataset.connection = "lost";
      show(body.dataset.lost);
    }, 3000);
    // If somebody has to sign in again, this is where the page notices.
    load();
  };

  const check = () => {
    // Until the stream is there, this is an answer like any other.
    const limit = stream?.readyState === EventSource.OPEN ? patience : 10000;
    if (stream && Date.now() - heard > limit) lose();
  };

  // The phone was put away, or changed its network: no pause now.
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
    stream?.close();
    stream = undefined;
  });
  addEventListener("pageshow", (event) => {
    if (event.persisted) hurry();
  });
  connect();
})();
