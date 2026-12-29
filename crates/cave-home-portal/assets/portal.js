// SPDX-License-Identifier: Apache-2.0
//
// Keeps a page with devices on it up to date while it is open.
//
// The page works without this script: it shows the home as it was when it was
// loaded, and every button is a form that loads it again. The script saves
// that. It takes the changes from the home (src/live.rs says what is sent),
// sends the forms without leaving the page, lets a light follow a finger on a
// slider, and says when it cannot hear the home. All its texts are in the page.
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
  // A slider sends by itself from now on, and its button for that is hidden.
  body.dataset.script = "runs";
  // A screen reader says what changes in these two. Only one can be seen.
  const notice = document.getElementById("notice");
  const spoken = document.getElementById("spoken");
  // How long the home may be silent, and how long a button or the stream may
  // take to be answered.
  const patience = Number(body.dataset.patience) * 1000;
  const inTime = 10000;
  // The same for what has a motor: a lock answers when its bolt has moved.
  const onTheWay = 45000;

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
    const name = place.querySelector("h1, h3");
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

  // Whether a place has this tile already. Its question may be open.
  const has = (place, html) => place.innerHTML.replace(` open=""`, "") === html;

  // Puts a new tile into its place. Whoever was on a button of the old one is
  // on the same button of the new one, or on the tile if that has none.
  const put = (place, tile) => {
    const buttons = () => [...place.querySelectorAll("a, button, summary")];
    const captions = () => buttons().map((button) => button.textContent).join();
    const before = captions();
    const focused = buttons().indexOf(document.activeElement);
    const question = place.querySelector("details");
    const isRead = question && question.open;
    place.textContent = "";
    place.appendChild(tile);
    // What stands above everything moves everything.
    if (place.id === "alarm") moved = performance.now();
    if (captions() !== before) {
      // The device has done what it was asked for, or somebody was faster.
      settle(place);
      touch(place);
    } else if (isRead) {
      // It is the same question.
      place.querySelector("details").open = true;
    }
    if (focused < 0) return;
    const button = buttons()[focused];
    if (!button) place.tabIndex = -1;
    focus(button || place);
  };

  // Makes a part of the page like `fresh` and leaves alone what is the same:
  // the focus or a finger may be on it.
  const renew = (old, fresh) => {
    if (old.nodeName !== fresh.nodeName) {
      old.replaceWith(fresh);
      return;
    }
    if (old.nodeName === "#text") {
      if (old.nodeValue !== fresh.nodeValue) old.nodeValue = fresh.nodeValue;
      return;
    }
    if (held.has(old)) {
      if (!agree(old, fresh)) {
        behind.add(old);
        return;
      }
      behind.delete(old);
      if (!finger) {
        clearTimeout(held.get(old));
        held.delete(old);
      }
    }
    for (const name of old.getAttributeNames()) {
      // A question stays open while somebody reads it.
      if (name !== "open" && !fresh.hasAttribute(name)) old.removeAttribute(name);
    }
    for (const name of fresh.getAttributeNames()) {
      const value = fresh.getAttribute(name);
      if (old.getAttribute(name) !== value) old.setAttribute(name, value);
    }
    const [before, after] = [old, fresh].map((part) => [...part.childNodes]);
    for (const [number, child] of after.entries()) {
      if (before[number]) renew(before[number], child);
      else old.appendChild(child);
    }
    for (const child of before.slice(after.length)) child.remove();
    // What somebody has moved does not go by its attribute any more, and what
    // they write is theirs until they send it.
    const isWritten = old.closest("[type=text]") === old;
    if (old.closest("input, select") === old && !isWritten) old.value = fresh.value;
  };

  // Shows what is new about a device in one of its places: a tile, or the part
  // of a page that is about this device alone.
  const fill = (place, fresh) => {
    if (!place.dataset.panel) {
      put(place, fresh);
      return;
    }
    const forms = () => [...place.querySelectorAll("form")];
    const before = new Map(forms().map((form) => [form, form.textContent]));
    const wasHere = place.contains(document.activeElement);
    // A window that somebody closes is a sentence less above the keys for a code.
    const keys = () =>
      [...place.querySelectorAll(".keys")].map((one) => one.getBoundingClientRect().top).join();
    const stood = keys();
    renew(place.firstElementChild, fresh);
    if (stood && keys() !== stood) moved = performance.now();
    for (const form of forms()) {
      if (form.textContent === before.get(form)) continue;
      // It is another button, and a code was for the one before.
      form.reset();
      settle(form);
      touch(form);
    }
    if (wasHere && !place.contains(document.activeElement)) {
      place.tabIndex = -1;
      focus(place);
    }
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

  // The devices that were asked for something and have said nothing since, each
  // with the moment of that. The home takes a wish at once, and whether the
  // device does it is another matter.
  const unheard = new Map();
  // Of these nobody can tell: a scene, "stop", the next track, louder where nobody
  // knows how loud it is, a speed that a fan has already, and what only guesses how
  // it is.
  const untold = ["run", "stop", "stop_slats", "next", "previous", "louder", "quieter"];
  const isTold = (form, place) =>
    !untold.includes(new FormData(form).get("action")) &&
    !form.querySelector("[aria-pressed=true]") &&
    !place.querySelector("[data-guess]");
  const expect = (form) => {
    const place = form.closest("[data-entity]");
    if (!place || !isTold(form, place)) return;
    const { entity } = place.dataset;
    const since = performance.now();
    unheard.set(entity, since);
    setTimeout(() => {
      if (unheard.get(entity) !== since) return;
      unheard.delete(entity);
      // Without the stream the page could not have heard it either. A phone may
      // have slept meanwhile.
      check();
      if (!stream || body.dataset.connection !== "open") return;
      const name = place.querySelector("h1, h3");
      if (name) tell(body.dataset.unheard.replace("{}", () => name.textContent));
    }, form.dataset.waits || form.dataset.moves ? onTheWay : inTime);
  };

  // Devices the home speaks of and the page does not have, not even after it
  // was loaded again.
  const elsewhere = new Set();

  const change = (message) => {
    const { entity, html } = message;
    unheard.delete(entity);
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
    for (const place of here) {
      // On a page a form also says where it comes back to.
      for (const form of forms) {
        form.setAttribute("action", `${body.dataset.forms}#${place.id}`);
      }
      // Something has changed that the tile does not show. A new one would
      // take the press of a finger that is on its button.
      if (!place.dataset.panel && has(place, template.innerHTML)) continue;
      const before = saysOf(place);
      fill(place, template.content.cloneNode(true).firstElementChild);
      const after = saysOf(place);
      if (after && after !== before) say(entity, after);
    }
  };

  // ---- the page once more ----

  // When a form was sent that leaves the page: one for a name, or one that
  // removes a room.
  let left = -inTime;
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
      } else if (answer.status === 404 && performance.now() - left > inTime) {
        // What the page is about is gone. The home has a page that says so.
        // Whoever has removed it here is on the way to the next page.
        location.reload();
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
    // What has come of a wish is on this page, and the home does not say it again.
    unheard.clear();
    const [alarm, danger] = [document, page].map((one) => one.getElementById("alarm"));
    if (!has(alarm, danger.innerHTML)) put(alarm, danger.firstElementChild);
    document.title = page.title;
    // The way back, which has the name of a room in it.
    const [head, now] = [document, page].map((one) => one.querySelector("header"));
    if (head.innerHTML !== now.innerHTML) head.replaceWith(now);
    // Everything but the tiles, and but what somebody has opened or pressed.
    const frame = (root) => {
      const copy = root.cloneNode(true);
      for (const place of places(copy)) place.textContent = "";
      for (const one of copy.querySelectorAll("*")) {
        for (const name of ["aria-busy", "open", "tabindex"]) one.removeAttribute(name);
      }
      return copy.innerHTML;
    };
    if (frame(main) === frame(fresh)) {
      const tiles = places(fresh);
      for (const [number, place] of places(main).entries()) {
        const tile = tiles[number];
        if (place.dataset.panel || !has(place, tile.innerHTML)) {
          fill(place, tile.firstElementChild);
        }
      }
      return;
    }
    const { activeElement } = document;
    if (activeElement && activeElement.closest("[type=text]")) {
      // Whoever writes is not disturbed, and a phone keeps its keyboard. The
      // rest is there as soon as the field is left.
      activeElement.addEventListener("blur", load, { once: true });
      return;
    }
    const place = activeElement && activeElement.closest("[data-entity], details");
    const controls = (one) => [...one.querySelectorAll("a, button, input, select, summary")];
    const at = place ? controls(place).indexOf(activeElement) : -1;
    // What is open stays open, with what somebody has written or ticked in it.
    for (const old of main.querySelectorAll("details")) {
      const same = page.getElementById(old.id);
      if (!old.open || !same) continue;
      same.open = true;
      for (const field of old.querySelectorAll("[type=text], [type=checkbox], select")) {
        const other = page.getElementById(field.id);
        if (!other) continue;
        other.value = field.value;
        other.checked = field.checked;
      }
    }
    main.replaceWith(fresh);
    // Every button may be somewhere else now.
    places(fresh).forEach(touch);
    const same = at >= 0 && document.getElementById(place.id);
    const control = same && (controls(same)[at] || same.querySelector("button"));
    if (control) focus(control);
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
  // The page may have come with one: a form has led to nothing.
  if (notice.textContent) show(notice.textContent, 30);

  // What to say about a button. That the home cannot be heard is more
  // important, and says why the button did nothing.
  const tell = (text) => {
    if (body.dataset.connection !== "lost") show(text, 30);
  };

  // ---- buttons ----

  // What is waited for until a motor is there. The page says so meanwhile. Most
  // of them answer at once, and nobody has to read that.
  const moving = new Set();
  const waitFor = async (done) => {
    moving.add(done);
    const soon = setTimeout(() => {
      if (body.dataset.connection !== "lost") show(body.dataset.moving, 45);
    }, 1000);
    await done;
    clearTimeout(soon);
    moving.delete(done);
    if (moving.size === 0 && notice.textContent === body.dataset.moving) tell("");
  };

  // The button of a form with several, from its press until the form is sent.
  let pressed;
  document.addEventListener("click", ({ target }) => {
    const button = target.closest("[name=action], [data-key]");
    if (!button) return;
    const { key } = button.dataset;
    if (!key) {
      pressed = button;
      return;
    }
    if (performance.now() - moved < 500) return;
    // A key writes into the field for the code. The field does not get the focus:
    // a phone would show its own keys over these.
    const field = button.form.querySelector("[name=code]");
    field.value = key === "-" ? field.value.slice(0, -1) : field.value + key;
  });

  // Whoever reads that it has not worked waits for nothing more.
  const come = async (form, done) => {
    const place = form.closest("[data-entity]");
    const hasFailed = await done;
    if (hasFailed && place) unheard.delete(place.dataset.entity);
  };

  // Sends a form. The promise is for the moment at which that has worked, or
  // the page says why it has not.
  const send = (form) => {
    const time = form.dataset.waits || form.dataset.moves ? onTheWay : inTime;
    const data = new FormData(form);
    // The buttons of an alarm say what they are for. A browser sends that by
    // itself, and a script has to.
    if (pressed && pressed.form === form) data.set("action", pressed.value);
    pressed = undefined;
    // Not `form.action`: that is the field with this name.
    const [request, end] = ask(form.getAttribute("action"), time, {
      method: "POST",
      body: new URLSearchParams(data),
    });
    if (notice.textContent !== body.dataset.moving) tell("");
    const done = come(form, outcome(request, end));
    if (form.dataset.moves) waitFor(done);
    return done;
  };

  // Whether it has not worked.
  const outcome = async (request, end) => {
    try {
      const answer = await request;
      if (leave(answer)) return;
      if (answer.ok) {
        // It is done, however long the page behind this answer takes.
        end();
        // Without a stream nobody else says what has come of it.
        if (!stream) load();
        return;
      }
      // The page about the problem says what to do.
      const page = new DOMParser().parseFromString(await answer.text(), "text/html");
      const what = page.querySelector("h1");
      const next = page.querySelector(".next");
      tell(what && next ? `${what.textContent}. ${next.textContent}` : body.dataset.failed);
      // The button here has not asked first. The one of the page does.
      if (answer.status === 409) load();
    } catch {
      tell(body.dataset.failed);
      lose();
    }
    return true;
  };

  // What a press is about: a tile, whose one button is a new one after each
  // change, a question, or a form that stays.
  const spotOf = (form, place) =>
    place.dataset.entity && !place.dataset.panel ? place : form.closest("details") || form;

  // The press that is on its way, by spot.
  const asked = new WeakMap();
  const settle = (spot) => {
    asked.delete(spot);
    spot.removeAttribute("aria-busy");
  };

  // When the button of a spot was pressed or became another one. A press
  // counts after half a second of rest: nobody has read a button that is
  // younger. The second tap of a double tap comes sooner, and so does a key
  // that is held down. By then the lamp may be on, and the button in the same
  // place would turn it off again.
  const touched = new WeakMap();
  const touch = (spot) => touched.set(spot, performance.now());
  const rests = (spot) => !touched.has(spot) || performance.now() - touched.get(spot) >= 500;

  document.addEventListener("keydown", (event) => {
    const { target } = event;
    if (target.closest("[type=range], select")) typed = performance.now();
    // A key that is held down is one press, however late it begins to repeat.
    if (event.repeat && event.key === "Enter" && target.closest("[data-entity], .together")) {
      event.preventDefault();
    }
  });

  // Nobody has answered a question for a minute. On a wall one press by mistake
  // would be the answer from then on.
  let unanswered;
  const closeQuestions = () => {
    for (const part of document.querySelectorAll(".question")) {
      const question = part.closest("details");
      const wasHere = part.contains(document.activeElement);
      question.open = false;
      if (wasHere) focus(question.querySelector("summary"));
    }
  };
  const closeLater = () => {
    clearTimeout(unanswered);
    unanswered = setTimeout(closeQuestions, 60000);
  };
  // The page may have come with one that is open.
  const first = document.querySelector(".question");
  if (first && first.closest("details").open) closeLater();

  // When the page has moved under the finger.
  let moved = -1000;

  // The button of a question. The second tap of a double tap does not close it
  // again. A question that opens below the edge of the screen comes into sight,
  // so far that its answer is above the finger: whoever taps on does not say yes.
  document.addEventListener("click", (event) => {
    if (performance.now() - moved < 1000) {
      // It was for what was there before.
      event.preventDefault();
      return;
    }
    const button = event.target.closest("summary");
    const place = button && button.closest("[data-entity], .together");
    if (!place) return;
    if (!rests(button)) {
      event.preventDefault();
      return;
    }
    touch(button);
    // Nobody has read the answer yet that is about to be there.
    touch(spotOf(button, place));
    closeLater();
    const question = button.closest("details");
    const { clientY } = event;
    setTimeout(() => {
      const { top, bottom } = question.getBoundingClientRect();
      const below = bottom + 16 - innerHeight;
      if (!question.open || below <= 0) return;
      const answers = question.querySelectorAll("button");
      const last = answers[answers.length - 1].getBoundingClientRect();
      moved = performance.now();
      scrollBy(0, Math.min(Math.max(below, last.bottom + 24 - clientY), top));
    });
  });

  document.addEventListener("submit", async (event) => {
    const form = event.target;
    // A form for a name leaves the page, as every form does by itself.
    const place = form.closest("[data-entity], .together");
    if (!place) {
      left = performance.now();
      return;
    }
    if (form.querySelector("button").getAttribute("aria-disabled")) {
      event.preventDefault();
      return;
    }
    // Where there is a field it shows at once what was chosen. The speeds of a
    // fan are buttons and nothing else, and the panel is a new one afterwards.
    const control = form.closest(".control");
    if (control && fieldOf(control) && new FormData(form).has("value")) {
      event.preventDefault();
      pick(form);
      return;
    }
    const spot = spotOf(form, place);
    const counts = rests(spot) && !asked.has(spot);
    touch(spot);
    if (!counts) {
      event.preventDefault();
      return;
    }
    // "Off" and "stop" are not to be undone by what a slider still has to say,
    // and every slider shows at once what has come of them.
    chosen.clear();
    held.forEach(clearTimeout);
    held.clear();
    expect(form);
    const request = send(form);
    // Not before the request: a browser that cannot make it sends the form.
    event.preventDefault();
    const question = form.closest("details");
    if (question) {
      // It has its answer.
      question.open = false;
      focus(question.querySelector("summary"));
    }
    asked.set(spot, request);
    spot.setAttribute("aria-busy", "true");
    await request;
    // The code of a lock is not kept, whatever has come of it.
    form.reset();
    // After the device has answered, this may be a newer one.
    if (asked.get(spot) === request) settle(spot);
  });

  // ---- sliders, colours and lists ----

  // Whether a finger or the button of a mouse is down, and when a key was
  // pressed on a slider or a list.
  let finger = false;
  let typed = 0;
  document.addEventListener("mousedown", () => {
    finger = true;
  });
  document.addEventListener("mouseup", () => {
    finger = false;
  });

  // A finger that has come down on a slider, until it slides. The slider goes
  // there at once, but the finger may only want to scroll the page, so nothing
  // counts before that is clear.
  let landed;
  document.addEventListener("touchstart", ({ target, touches }) => {
    finger = true;
    const [{ clientX, clientY }] = touches;
    const isOnASlider = target.closest("[type=range]");
    landed = isOnASlider && { field: target, value: target.value, clientX, clientY };
  });
  document.addEventListener("touchmove", ({ touches }) => {
    if (!landed || landed.isScrolling) return;
    const [{ clientX, clientY }] = touches;
    const aside = Math.abs(clientX - landed.clientX);
    if (aside <= Math.abs(clientY - landed.clientY)) return;
    const { field, value } = landed;
    landed = undefined;
    if (field.value !== value) move(field, Boolean(field.dataset.follows));
  });
  document.addEventListener("touchend", () => {
    finger = false;
    // Not before the slider has said that it was changed.
    setTimeout(() => {
      landed = undefined;
    });
  });
  document.addEventListener("touchcancel", () => {
    finger = false;
  });
  // The browser says that the page scrolls. The finger still moves, and the
  // slider will still say that it was changed. Safari before 13 does not say
  // it, but its sliders do not go to a finger.
  document.addEventListener("pointercancel", () => {
    if (!landed) return;
    landed.isScrolling = true;
    landed.field.value = landed.value;
  });

  const fieldOf = (control) => control.querySelector("[type=range], [type=color], select");

  // What somebody has set and the device has not said yet. It stays as it is
  // for two seconds after the last move: what a lamp says meanwhile is where it
  // was a moment ago, and would pull the slider away from the finger. Then the
  // page shows again where the device says it is.
  const held = new Map();
  // Those of which the device has said something else meanwhile.
  const behind = new Set();
  const hold = (control) => {
    clearTimeout(held.get(control));
    const wait = () => {
      // One that is not on the page any more is for no device.
      const { entity } = (control.closest("[data-entity]") || control).dataset;
      // It does not go back without a word.
      if (finger || sending || chosen.size > 0 || unheard.has(entity)) {
        hold(control);
        return;
      }
      held.delete(control);
      const field = fieldOf(control);
      const isAsSaid = field.value === field.getAttribute("value");
      if (behind.delete(control) || !isAsSaid) load();
    };
    held.set(control, setTimeout(wait, 2000));
  };

  const agree = (control, fresh) => {
    const [here, there] = [control, fresh].map(fieldOf);
    return !here || !there || here.value === there.value;
  };

  // What the device is still to be asked for, by what it is about. Of a finger
  // that moves only the last place counts.
  const chosen = new Map();
  let sending = false;
  let sent = 0;
  let soon;

  // One after the other, so that the last one arrives last, and three a second
  // at most. A key that is held down counts when it is let go.
  const askNext = async () => {
    clearTimeout(soon);
    if (sending || chosen.size === 0) return;
    const rest = Math.max(sent + 334, typed + 600) - performance.now();
    if (rest > 0) {
      soon = setTimeout(askNext, rest);
      return;
    }
    const [[about, form]] = chosen;
    chosen.delete(about);
    // The other one of two temperatures goes along. What somebody has set a
    // moment ago the device may not have said yet.
    const other = form.querySelector("[name=other]");
    const field = other && document.getElementById(other.dataset.of);
    if (field && held.has(field.closest(".control"))) other.value = field.value;
    sending = true;
    sent = performance.now();
    // What is there already does not come once more.
    const one = fieldOf(form.closest(".control"));
    if (one.value !== one.getAttribute("value")) expect(form);
    const request = send(form);
    // Whoever sends a blind somewhere else does not wait until it is there.
    if (!form.dataset.moves) await request;
    sending = false;
    askNext();
  };

  // Somebody has moved `field`, or it was moved by a button next to it.
  const move = (field, isLast) => {
    const control = field.closest(".control");
    hold(control);
    field.removeAttribute("data-unknown");
    const level = control.querySelector(".level");
    if (level) {
      // Half a degree has a comma in German and in Turkish.
      const number = Number(field.value).toLocaleString(document.documentElement.lang);
      const says = control.dataset.says.replace("{}", number);
      level.textContent = says;
      field.setAttribute("aria-valuetext", says);
    } else {
      field.removeAttribute("aria-valuetext");
    }
    if (!isLast) return;
    const { form } = field;
    chosen.set(new FormData(form).get("action"), form);
    askNext();
  };

  // A button with a value: the next ten of a slider, the next half degree, or a
  // colour. The form has the next one after what the device says, where a slider
  // may only be close to that. After the first press it goes on from the slider,
  // and counts in hundredths: those of a step add up without a rest.
  const pick = (form) => {
    const control = form.closest(".control");
    const field = fieldOf(control);
    const step = Math.round(form.dataset.step * 100);
    if (step && held.has(control)) {
      const by = Math.abs(step);
      const at = Math.round(field.value * 100) / by;
      field.value = ((step < 0 ? Math.ceil(at) - 1 : Math.floor(at) + 1) * by) / 100;
    } else {
      field.value = new FormData(form).get("value");
    }
    move(field, true);
  };

  // Whether this is a slider, a colour or a list. The code of a lock waits for
  // its button.
  const isSet = (target) => target.closest(".control") && !target.closest("[type=text]");

  // A light follows the finger. Everything else waits until it is let go.
  document.addEventListener("input", ({ target }) => {
    if (landed || !isSet(target)) return;
    move(target, Boolean(target.dataset.follows));
  });
  document.addEventListener("change", ({ target }) => {
    if (!isSet(target) || (landed && landed.isScrolling)) return;
    // A list has a window of its own, and the finger went up in there.
    finger = false;
    // What a light has not heard yet is where a finger came down that did not
    // move.
    move(target, Boolean(landed) || !target.dataset.follows);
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
  document.addEventListener("visibilitychange", () => {
    // A tablet that sleeps has no minute. Whoever wakes it up has not asked.
    if (document.visibilityState === "hidden") closeQuestions();
    hurry();
  });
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
