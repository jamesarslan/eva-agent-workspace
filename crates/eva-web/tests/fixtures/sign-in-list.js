// The list behind /login, on Models and in First steps: found first, searched by words, each row on its own way.
// A key is asked in a hidden field, checked before anything is kept, and is nowhere on the page afterwards.
(async () => {
  const original = window.fetch;
  const $ = sel => document.querySelector(sel);
  const check = (v, why) => { if (!v) throw new Error(why); };
  const wait = async (probe, why) => {
    const end = performance.now() + 6000;
    while (!probe()) {
      check(performance.now() < end, why);
      await new Promise(resolve => requestAnimationFrame(resolve));
    }
  };
  const row = (id, name, kind, state, more = {}) => ({ id, name, about: "demo", words: [], rare: false, ready: false, kind, state, note: "", ...more });
  const secret = "gsk_made-up-right-0001", miniSecret = "sk-cp-made-up-minimax-01", checks = [], added = [], asked = [], removed = [];
  const cgDeletes = [], cgSignOuts = [];
  const WELCOME = "You're using your ChatGPT plan. What Eva Native asks these models counts towards your plan. See and limit it in ChatGPT's settings, under Usage.";
  const MANAGE = "https://chatgpt.com/settings/usage";
  let saved = [], connections = [], profiles = [], ownAccounts = [], hostCodex = true, signInLoads = 0, routerDelay = 0;
  let signInMode = "ok", loginId = "", nextVp = 1, cgNext = "bad", cgWaiting = null;
  let waitForPrograms;
  let qwenInstalled = false, qwenSignIn = "missing", qwenRecheckState = "not_checked";
  const currentRows = () => {
    const codexAccounts = [
      ...(hostCodex ? [{ id: "", label: "Codex", ready: true }] : []),
      ...profiles.filter(p => p.agent === "codex" && !p.existing).map(p => ({ id: p.id, label: p.label, ready: p.ready })),
    ];
    const count = [...codexAccounts, ...ownAccounts].filter(a => a.ready).length;
    const state = count > 1 ? "signed in · " + count + " accounts" : count ? "signed in" : "sign in";
    const groqReady = saved.some(r => r.provider === "Groq");
    return [
      row("chatgpt", "ChatGPT", "chatgpt", state, {
        agent: "codex", ready: count > 0, words: ["codex", "plus"], accounts: codexAccounts, own: ownAccounts,
      }),
      row("claude", "Claude Code", "program", "sign in", {
        agent: "claude", accounts: [], note: "A Claude plan answers only through Claude Code, Anthropic's own program.",
      }),
      row("openrouter", "OpenRouter", "openrouter", "sign in", { page: "https://openrouter.ai/keys" }),
      row("key", "Another key", "any_key", "paste a key"),
      row("local", "This computer", "local", "see what runs here"),
      row("google-cloud", "Google Cloud", "google", "sign in", { rare: true, words: ["vertex"] }),
      row("groq", "Groq", "key", groqReady ? "key found · 1 model" : "paste a key", {
        rare: true, ready: groqReady, page: "https://console.groq.com/keys",
      }),
      row("minimax", "MiniMax", "key", "paste a key", {
        rare: true, page: "https://platform.minimax.io/console/plan",
        note: "The M Plan of MiniMax is made for work that you sit at. For routines MiniMax recommends a key that you pay by use.",
      }),
      row("qwen", "Qwen Code", "program", qwenInstalled ? (qwenSignIn === "signed_in" ? "signed in" : "sign in") : "not installed", {
        rare: true, acp: true, agent: "qwen", ready: qwenSignIn === "signed_in", installed: qwenInstalled,
        install: "npm install -g @qwen-code/qwen-code@latest",
        install_page: "https://qwenlm.github.io/qwen-code-docs/en/users/quickstart/",
        login: "qwen", inside: "/auth", inside_out: "/logout", logout: "qwen", preset: "qwen-login",
        note: "Demo Qwen note before start.",
      }),
      row("zai-plan", "Z.AI plan", "no", "not possible", { rare: true, why: "Demo reason why not." }),
      row("address", "Another address", "address", "paste an address", { rare: true, words: ["custom", "url"] }),
    ];
  };
  const makeProfile = (agent, label, existing, ready) => ({
    id: "vp_" + String(nextVp++).padStart(32, "a"), agent, label, existing, in_use: false, installed: true,
    ready, state: ready ? "ready" : "saved", model: "", billing: "", detail: "",
  });
  window.fetch = async (url, opts = {}) => {
    const target = new URL(url, location.href);
    check(target.origin === location.origin, "external contact");
    const path = target.pathname;
    check(!target.search.includes("made-up") && !location.href.includes("made-up"), "a key in an address");
    // Like the daemon, the settings name a program that signs in by itself only once it is here.
    if (path === "/api/settings/harness" && (opts.method || "GET") === "GET") {
      if (waitForPrograms) await waitForPrograms;
      const settings = await (await original.call(window, url, opts)).json();
      if (qwenInstalled) settings.available_agents.push({ id: "qwen", label: "Qwen Code", kind: "cli", available: true, ready: true,
        detail: "", sign_in: qwenSignIn, supports_chat: true, supports_runs: false, supports_plan: false, login_preset: "qwen-login", wb_profile: null });
      return Response.json(settings);
    }
    if (path === "/api/local/sign-ins") {
      signInLoads++;
      return Response.json({ sign_ins: currentRows() });
    }
    if (path === "/api/local/sign-ins/check") {
      const body = JSON.parse(opts.body);
      checks.push(body);
      if (body.id === "address") {
        if (!body.key) {
          if (body.address === "https://open.example/v1") {
            return Response.json({
              needs_key: false, name: "Open Demo", provider: "openai_compat",
              base_url: "https://open.example/v1", models: ["open-1", "open-2"],
            });
          }
          if (body.address === "https://keyed.example/v1") {
            return Response.json({ needs_key: true, name: "Keyed Demo", base_url: "https://keyed.example/v1" });
          }
          return Response.json({ error: "Demo server does not answer.", code: "address" }, { status: 400 });
        }
        if (body.key !== secret) return Response.json({ error: "Keyed Demo does not take this key. Nothing was kept.", code: "key" }, { status: 400 });
        return Response.json({
          id: "address", name: "Keyed Demo", provider: "openai_compat",
          base_url: body.address, models: ["keyed-1"],
        });
      }
      if (body.key === miniSecret) {
        return Response.json({
          id: "minimax", name: "MiniMax", provider: "openai_compat",
          base_url: "https://api.minimax.io/v1", models: ["MiniMax-M4"],
        });
      }
      if (body.key !== secret) return Response.json({ error: "Groq does not take this key. Nothing was kept.", code: "key" }, { status: 400 });
      if (!body.id) return Response.json({ whose: [{ id: "groq", name: "Groq" }, { id: "minimax", name: "MiniMax" }] });
      return Response.json({ id: "groq", name: "Groq", provider: "groq", base_url: "", models: ["demo-large", "demo-small"] });
    }
    if (path === "/api/local/chatgpt" && (opts.method || "GET") === "GET") {
      return Response.json({ accounts: ownAccounts, button: "Continue with ChatGPT", using: "Using ChatGPT plan", manage: MANAGE });
    }
    if (path === "/api/local/chatgpt/sign-in" && opts.method === "POST") {
      if (cgNext === "bad") {
        cgWaiting = { id: "wait-bad", done: false };
        return Response.json({ id: "wait-bad", open: "https://evil.example/oauth", port: 1455, minutes: 10, elsewhere: null });
      }
      if (cgNext === "ssh") {
        cgWaiting = { id: "wait-ssh", done: false };
        return Response.json({
          id: "wait-ssh", open: "http://127.0.0.1:1455/start", port: 1455, minutes: 10,
          elsewhere: "Open this page in a browser on the computer where Eva runs. From another computer, first run there: ssh -L 1455:127.0.0.1:1455 and the name of Eva's computer.",
        });
      }
      cgWaiting = { id: "wait-ok", done: cgNext !== "paste" };
      return Response.json({
        id: "wait-ok", open: "https://auth.openai.com/oauth/authorize?demo=1", port: 1455, minutes: 10,
        paste_return: true, elsewhere: cgNext === "paste" ? "Remote" : null,
      });
    }
    if (path === "/api/local/chatgpt/sign-in/wait-ok/return" && opts.method === "POST") {
      check(JSON.parse(opts.body).link === "http://127.0.0.1:1455/auth/callback?code=example", "wrong address submitted");
      cgWaiting.done = true;
      return Response.json({ waiting: true });
    }
    if (path.startsWith("/api/local/chatgpt/sign-in/") && opts.method === "DELETE") {
      cgDeletes.push(path.slice("/api/local/chatgpt/sign-in/".length));
      cgWaiting = null;
      return Response.json({ ok: true });
    }
    if (path.startsWith("/api/local/chatgpt/sign-in/") && (opts.method || "GET") === "GET") {
      const id = path.slice("/api/local/chatgpt/sign-in/".length);
      if (!cgWaiting || cgWaiting.id !== id) {
        return Response.json({ error: "Eva no longer waits for this sign-in. Start again." }, { status: 400 });
      }
      if (!cgWaiting.done) return Response.json({ waiting: true, result: null });
      const account = { id: "cg_demo", label: "person@example.com", signed_in: true, uses_plan: true, ready: true };
      if (!ownAccounts.some(a => a.id === account.id)) ownAccounts.push(account);
      cgWaiting = null;
      return Response.json({
        waiting: false,
        result: { ok: true, account, welcome: WELCOME, manage: MANAGE, models_problem: null },
      });
    }
    if (path === "/api/local/chatgpt/models") {
      const acc = target.searchParams.get("account") || "cg_demo";
      return Response.json({
        account: acc, using: "Using ChatGPT plan", manage: MANAGE,
        models: [
          { id: "gpt-demo", label: "GPT Demo", efforts: ["medium", "high"], default_effort: "medium", lane: "lane:" + acc + "/gpt-demo" },
          { id: "gpt-fast", label: "GPT Fast", efforts: [], default_effort: "", lane: "lane:" + acc + "/gpt-fast" },
        ],
      });
    }
    if (path === "/api/local/chatgpt/sign-out" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      cgSignOuts.push(body);
      ownAccounts = ownAccounts.filter(a => a.id !== body.account);
      return Response.json({ ok: true, says: "You are signed out. Eva's sign-in is no longer valid at OpenAI." });
    }
    if (path === "/api/local/model-router/provider" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      added.push(body);
      const id = "g" + added.length;
      const isGroq = body.provider === "groq";
      saved.push({ kind: "shared_provider", id, connection_id: "shared:" + id, label: body.label, provider: isGroq ? "Groq" : body.label, provider_id: body.provider, model: body.model, ready: true });
      connections.push({ id: "shared:" + id, label: body.label, provider: isGroq ? "Groq" : body.label, model: body.model, ready: true, shared: true, managed: false, chat_agents: ["harness"] });
      return Response.json({ ok: true, id, model: body.model, set_default: body.set_default });
    }
    if (path === "/api/local/model-router/provider/g1" && opts.method === "DELETE") {
      removed.push(path);
      saved = saved.filter(r => r.id !== "g1");
      connections = connections.filter(c => c.id !== "shared:g1");
      return Response.json({ ok: true });
    }
    if (path === "/api/local/servers") return Response.json({ endpoints: [] });
    if (path === "/api/local/lanes") return Response.json({ lanes: [] });
    if (path === "/api/local/model-connections") {
      const ownCatalog = ownAccounts.filter(a => a.ready).flatMap(a => [
        {
          id: "lane:" + a.id + "/gpt-demo", kind: "lane", selector: "lane:" + a.id + "/gpt-demo",
          engine: "harness", provider: "chatgpt", provider_label: "ChatGPT", model: "gpt-demo",
          model_label: "GPT Demo", thinking_levels: ["medium", "high"], default_thinking: "medium",
          ready: true, can_use_in_chat: true, can_use_in_work: true,
        },
        {
          id: "lane:" + a.id + "/gpt-fast", kind: "lane", selector: "lane:" + a.id + "/gpt-fast",
          engine: "harness", provider: "chatgpt", provider_label: "ChatGPT", model: "gpt-fast",
          model_label: "GPT Fast", thinking_levels: [], default_thinking: "",
          ready: true, can_use_in_chat: true, can_use_in_work: true,
        },
      ]);
      return Response.json({
        model_connections: connections, connection_support: {}, vendor_profiles: profiles,
        catalog: ownCatalog,
        agent_sign_in: {
          codex: { installed: true, sign_in: hostCodex ? "signed_in" : "signed_out" },
          claude: { installed: true, sign_in: "signed_out", host_browser: true },
        },
      });
    }
    if (path === "/api/local/agent-profiles" && opts.method === "POST") {
      const body = JSON.parse(opts.body);
      asked.push(body);
      if (body.action === "host" && body.agent === "qwen") {
        qwenInstalled = true;
        qwenSignIn = qwenRecheckState;
        return Response.json({ installed: true, sign_in: qwenSignIn, models: [] });
      }
      if (body.action === "models") return Response.json({ models: ["demo-plan-model"] });
      if (body.action === "add") {
        const created = makeProfile(body.agent, body.label, Boolean(body.existing), false);
        profiles.push(created);
        return Response.json({ profile: created });
      }
      if (body.action === "check") {
        const found = profiles.find(p => p.id === body.id);
        found.ready = true;
        found.state = "ready";
        return Response.json({ profile: found });
      }
      if (body.action === "sign_in") {
        if (signInMode === "offline") return Response.json({ error: "could not reach host", code: "agent_profile" }, { status: 504 });
        if (signInMode === "other") return Response.json({ error: "failed", code: "agent_profile" }, { status: 400 });
        loginId = body.id;
        return Response.json({ method: body.method, request_id: "b".repeat(32), expires_in: 300, url: "https://auth.openai.com/codex/device",
          ...(body.method === "device" ? { user_code: "DEMO-1234" } : {}) });
      }
      if (body.action === "poll") {
        const found = profiles.find(p => p.id === loginId);
        found.ready = true;
        found.state = "ready";
        return Response.json({ state: "complete", profile: found });
      }
      if (body.action === "sign_out") {
        if (body.id) {
          const found = profiles.find(p => p.id === body.id);
          if (found) { found.ready = false; found.state = "sign_in"; }
        } else if (body.agent === "codex") {
          hostCodex = false;
          for (const p of profiles) if (p.agent === "codex" && p.existing) { p.ready = false; p.state = "sign_in"; }
        }
        return Response.json({ ok: true });
      }
      return Response.json({ ok: true });
    }
    if (path === "/api/local/model-router") {
      if (routerDelay) await new Promise(resolve => setTimeout(resolve, routerDelay));
      const report = await (await original(url, opts)).json();
      return Response.json({ ...report, env_keys: [], defaults_revision: "r0", has_agent_defaults: false, active_default: null, routes: saved });
    }
    return original(url, opts);
  };
  const listed = () => [...document.querySelectorAll("#models-sign-in .sign-in-row")].map(one => one.dataset.signIn);
  const at = id => $('#models-sign-in [data-sign-in="' + id + '"]');
  const find = text => { const box = $("#sign-in-find"); box.value = text; box.dispatchEvent(new Event("input", { bubbles: true })); };
  const dialog = () => $("dialog.studio-sheet[open]");
  const modal = () => $("#agent-profile-dialog[open]");
  const button = (text, root = dialog()) => [...(root?.querySelectorAll("button") || [])].find(one => one.textContent === text);
  const noKey = () => !document.documentElement.outerHTML.includes("made-up") &&
    !location.href.includes("made-up") &&
    [...document.querySelectorAll("input")].every(one => !one.value.includes("made-up")) &&
    !JSON.stringify([{ ...localStorage }, { ...sessionStorage }]).includes("made-up");
  const checkFit = () => {
    check(document.documentElement.scrollWidth <= innerWidth + 1, "page overflow");
    for (const open of document.querySelectorAll("dialog[open]")) {
      check(open.scrollWidth <= open.clientWidth + 1, "dialog overflow: " + open.id);
    }
  };
  try {
    const { allowedChatGptUrl, looksLikeKey } = await import("/ui/sign-in-list.js");
    const { engineLabel } = await import("/ui/agent-model.js");
    check(looksLikeKey(secret) && looksLikeKey("fw_madeup123456") && looksLikeKey("nvapi-madeup1234") &&
      looksLikeKey("csk-madeup123456") && looksLikeKey("rqsty-madeup1234") &&
      looksLikeKey("b10_madeup123456") && looksLikeKey("tgp_madeup123456") &&
      looksLikeKey("abc1234567890defghijklmnop99") &&
      !looksLikeKey("https://example.com/1234567890abcdef") && !looksLikeKey("openrouter"), "looksLikeKey rule mismatch");
    check(Boolean(allowedChatGptUrl("https://auth.openai.com/oauth/authorize")) &&
      Boolean(allowedChatGptUrl("http://127.0.0.1:1455/cb")) &&
      Boolean(allowedChatGptUrl("http://localhost:1455/cb")) &&
      Boolean(allowedChatGptUrl("http://[::1]:1455/cb")) &&
      !allowedChatGptUrl("http://auth.openai.com/oauth") &&
      !allowedChatGptUrl("https://auth.openai.com.evil.example/") &&
      !allowedChatGptUrl("https://evil.example/") &&
      !allowedChatGptUrl("http://192.168.1.1:1455/") &&
      !allowedChatGptUrl("javascript:alert(1)"), "allowedChatGptUrl rule mismatch");
    check(engineLabel("copilot") === "GitHub Copilot" && engineLabel("grok") === "Grok Build" &&
      engineLabel("cursor") === "Cursor" && engineLabel("kimi") === "Kimi Code" &&
      engineLabel("qwen") === "Qwen Code" && engineLabel("opencode") === "OpenCode" &&
      engineLabel("goose") === "Goose" && engineLabel("gemini") === "Gemini CLI", "ACP engine labels missing");

    location.hash = "#/models";
    await wait(() => at("chatgpt"), "the list is not on Models");
    check($(".models-page").firstElementChild === $("#models-sign-in"), "the list is not the first thing");
    check(listed().join() === "chatgpt,claude,openrouter,key,local", "wrong first rows: " + listed());
    check(at("chatgpt").querySelector(".mark.ok") && at("chatgpt").innerText.includes("signed in"), "what is there already is not said");
    checkFit();

    // A key pasted into Find hides at once, does no search, and offers one Take it row.
    find(secret);
    check($("#sign-in-find").type === "password", "pasted key stays readable in Find");
    check(listed().join() === "take-key" && at("take-key").innerText.includes("This is a key. Take it"), "missing take-key row");
    check(!$("#models-sign-in").innerText.includes("Nothing here has that name"), "searched for a key");
    checkFit();
    at("take-key").click();
    await wait(dialog, "take-key did not open openKey");
    check($("#sign-in-find").value === "" && $("#sign-in-find").type === "search", "Find was not emptied");
    check(dialog().querySelector("#sign-in-key").type === "password" && dialog().querySelector("#sign-in-key").value === secret,
      "openKey did not receive hidden key");
    check(document.activeElement === button("Check the key"), "Check the key not focused");
    check(!document.documentElement.outerHTML.includes("made-up") &&
      !location.href.includes("made-up") &&
      !JSON.stringify([{ ...localStorage }, { ...sessionStorage }]).includes("made-up"), "key leaked");
    checkFit();
    button("Cancel").click();
    await wait(() => !dialog(), "take-key dialog stays");
    await wait(noKey, "key survived cancel");

    // Words find the rare ones too, and a way that is not possible says why.
    find("vertex");
    check(listed().join() === "google-cloud", "words do not find it: " + listed());
    find("zai-plan");
    at("zai-plan").click();
    check($("#models-sign-in").innerText.includes("Demo reason why not.") && !dialog(), "no reason");
    find("nothing-like-this");
    check($("#models-sign-in").innerText.includes("Nothing here has that name"), "an empty list without a word");
    find("");
    $("#sign-in-more").click();
    check(listed().length === currentRows().length && document.activeElement === at("google-cloud"), "not all ways");

    // openKey shows one.note as a visible warning note above the key field before anything is typed.
    at("minimax").click();
    await wait(dialog, "no field for MiniMax");
    const miniNote = dialog().querySelector(".studio-note.warn");
    check(miniNote && miniNote.textContent.includes("M Plan of MiniMax"), "openKey did not show row note before typing");
    check(miniNote.compareDocumentPosition(dialog().querySelector("#sign-in-key")) & Node.DOCUMENT_POSITION_FOLLOWING,
      "row note is not above key field");
    checkFit();
    button("Cancel").click();
    await wait(() => !dialog(), "MiniMax dialog stayed open");

    // any_key shows the found service's warning note before saving too.
    at("key").click();
    await wait(dialog, "no field for any_key note check");
    dialog().querySelector("#sign-in-key").value = miniSecret;
    button("Check the key").click();
    await wait(() => dialog()?.querySelector("#sign-in-model"), "any_key did not find MiniMax");
    check(dialog().querySelector(".studio-note.warn")?.textContent.includes("M Plan of MiniMax"),
      "any_key did not show found service note before saving");
    checkFit();
    button("Cancel").click();
    await wait(() => !dialog(), "any_key MiniMax dialog stayed open");
    check(!added.length && noKey(), "key kept after any_key cancel");

    // A key: hidden, refused in place, then checked and only after that kept.
    at("groq").click();
    await wait(dialog, "no field for the key");
    const key = () => dialog().querySelector("#sign-in-key");
    check(key().type === "password" && document.activeElement === key(), "the key is not hidden or not ready to type");
    check(dialog().querySelector('a[href="https://console.groq.com/keys"]'), "no way to get a key");
    checkFit();
    key().value = "gsk_made-up-wrong-0002";
    button("Check the key").click();
    await wait(() => dialog().innerText.includes("does not take this key"), "a refused key is not said");
    check(!added.length, "a refused key was kept");
    key().value = secret;
    button("Check the key").click();
    await wait(() => dialog()?.querySelector("#sign-in-model"), "no choice of a model");
    check(checks.at(-1).id === "groq" && !added.length && noKey(), "the key shows, or was kept before the choice");
    dialog().querySelector("#sign-in-model").value = "demo-small";
    const loadsBeforeKey = signInLoads;
    // The row can be ready before the list of routes has come. The sheet waits for it.
    routerDelay = 400;
    button("Use this model").click();
    await wait(() => added.length === 1 && !dialog(), "the account was not saved");
    check(added[0].api_key === secret && added[0].provider === "groq" && added[0].model === "demo-small" && added[0].set_default, "wrong account");
    // List reloads, status line stands inside #models-sign-in above the rows.
    await wait(() => signInLoads > loadsBeforeKey && at("groq")?.querySelector(".mark.ok"), "list did not reload after key");
    const status = $("#models-sign-in .sign-in-status");
    check(status && status.textContent.includes("Added Groq with demo-small"), "status line missing inside list");
    check(status.compareDocumentPosition($("#models-sign-in .sign-in-rows")) & Node.DOCUMENT_POSITION_FOLLOWING,
      "status line is not above rows");
    check(noKey(), "the key stays on the page");

    // Clicking a ready key row opens the small sheet with Use it / Put in another key / Take the key away.
    at("groq").click();
    await wait(() => dialog() && button("Take the key away"), "no ready sheet for Groq");
    routerDelay = 0;
    check(button("Use it") && button("Put in another key") && button("Take the key away"), "missing Groq sheet buttons");
    checkFit();
    const loadsBeforeRemove = signInLoads;
    button("Take the key away").click();
    await wait(() => $(".model-account-dialog[open]")?.innerText.includes("Remove “Groq”"), "Take the key away did not open Accounts remove");
    button("Remove", $(".model-account-dialog[open]")).click();
    await wait(() => removed.length === 1 && signInLoads > loadsBeforeRemove && !at("groq")?.querySelector(".mark.ok"), "Groq key was not taken away");

    // A key that does not say whose it is: the person says it, nobody else is asked.
    at("key").click();
    await wait(dialog, "no field for another key");
    key().value = secret;
    button("Check the key").click();
    await wait(() => dialog().querySelector("select"), "nobody asks whose key it is");
    check(checks.at(-1).id === "", "a service was guessed");
    const whose = dialog().querySelector("select");
    whose.value = "groq";
    whose.dispatchEvent(new Event("change"));
    button("Check the key").click();
    await wait(() => dialog()?.querySelector("#sign-in-model"), "the named service was not asked");
    button("Cancel").click();
    await wait(() => !dialog(), "the dialog stays");
    check(added.length === 1 && noKey(), "a key was kept after Cancel");

    // ChatGPT row opens ChatGPT sheet with Codex account Use it + Sign in with your browser + Through Codex.
    for (const times of [1, 2]) {
      asked.length = 0;
      at("chatgpt").click();
      await wait(() => dialog() && button("Use it"), "no ChatGPT sheet with Use it");
      check(button("Sign in with your browser") && button("Through Codex") && button("Sign out"), "missing ChatGPT sheet buttons");
      checkFit();
      button("Use it").click();
      await wait(() => asked.at(-1)?.action === "models" && $(".profile-model-picker"), "the models of ChatGPT are not offered");
      check(!modal(), "a form for a new sign-in opens");
      check(asked.map(one => one.action).join() === (times === 1 ? "add,check,models" : "check,models"), "wrong steps: " + asked.map(one => one.action));
      check(times > 1 || asked[0].existing === true && asked[0].agent === "codex", "a separate sign-in was made");
    }

    // Signed-out ChatGPT offers "Sign in with your browser" first, then "Through Codex".
    // Through Codex opens folded ChatGPT with Codex sheet, offline stays open, retry works.
    profiles = [];
    hostCodex = false;
    $('#agent-profiles [aria-label="Refresh agent sign-ins"]').click();
    $("#models-refresh").click();
    await wait(() => at("chatgpt") && !at("chatgpt").querySelector(".mark.ok") && !$("#agent-profiles").inert, "ChatGPT did not become signed out");
    asked.length = 0;
    at("chatgpt").click();
    await wait(() => dialog() && button("Sign in with your browser") && button("Through Codex"), "ChatGPT sheet did not offer two ways");
    check(document.activeElement === button("Sign in with your browser"), "Sign in with your browser not focused first");
    checkFit();
    button("Through Codex").click();
    await wait(modal, "ChatGPT with Codex sheet did not open");
    check($("#agent-profile-title").textContent === "ChatGPT with Codex", "wrong Codex title");
    check($("#agent-profile-more") && !$("#agent-profile-more").open &&
      $("#agent-profile-more summary").textContent === "More choices", "choices not folded under More choices");
    check(document.activeElement === button("Continue to OpenAI", modal()), "main button does not have focus");
    checkFit();
    // Offline error stays open inside sheet with plain OpenAI + internet wording.
    signInMode = "offline";
    modal().querySelector("form").requestSubmit(document.activeElement);
    await wait(() => modal()?.innerText.includes("OpenAI could not be reached"), "offline error missing in sheet");
    check(modal().innerText.includes("internet connection") && !modal().innerText.includes("Refresh the profiles"),
      "wrong offline wording: " + modal().innerText);
    check(asked[0].action === "add" && asked[0].label === "Codex" && asked[0].existing === false, "next free name not used");
    checkFit();
    // Other start error stays open with did-not-begin wording.
    signInMode = "other";
    button("Try again", modal()).click();
    await wait(() => modal()?.innerText.includes("Sign-in did not begin"), "generic start error missing");
    // Retry succeeds -> list reloads, status stands inside #models-sign-in above rows, no "Codex · Signed out" above ready Codex!
    signInMode = "ok";
    const loadsBeforeLogin = signInLoads;
    button("Try again", modal()).click();
    await wait(() => !modal() && signInLoads > loadsBeforeLogin && at("chatgpt")?.querySelector(".mark.ok"), "list did not update after ChatGPT sign-in");
    const signInStatus = $("#models-sign-in .sign-in-status");
    check(signInStatus.textContent.includes("Codex is signed in"), "sign-in result not in list status line");
    const statusBox = signInStatus.getBoundingClientRect();
    check(statusBox.top >= -1 && statusBox.bottom <= innerHeight + 1, "status line not scrolled into view");
    check(!$("#models-needs-sign-in").innerText.includes("Codex"), "Codex Signed out stands above ready Codex");

    // First steps says so too.
    location.hash = "#/first-steps";
    await wait(() => $(".setup-path #models-sign-in:not([hidden])") && at("chatgpt")?.querySelector(".mark.ok"), "First steps still shows ChatGPT signed out");
    location.hash = "#/models";
    await wait(() => $(".models-page") && at("chatgpt")?.querySelector(".mark.ok") && !$("#agent-profiles").inert && $("#models-refresh:enabled"), "no way back to Models");

    // Multi-account sign-out (host + separate) + confirmation sentence + Accounts Manage Sign out & Remove.
    hostCodex = true;
    const loadsBeforeMulti = signInLoads;
    $('#agent-profiles [aria-label="Refresh agent sign-ins"]').click();
    $("#models-refresh").click();
    // Both the cached row and the refreshed row are signed in. Wait for the new account count.
    await wait(() => signInLoads > loadsBeforeMulti && !$("#agent-profiles").inert &&
      at("chatgpt")?.textContent.includes("signed in · 2 accounts"), "multi-account refresh");
    at("chatgpt").click();
    await wait(() => dialog() && dialog().querySelectorAll(".sign-in-ready-row").length === 2, "multi-account sign-out rows missing");
    checkFit();
    // First sign out computer's own Codex: warns about every program on this computer, sends {action:"sign_out", agent:"codex"}.
    const hostOut = button("Sign out", dialog().querySelector(".sign-in-ready-row"));
    hostOut.click();
    await wait(() => dialog()?.innerText.includes("Codex on this computer is signed out too, in every program."),
      "missing computer sign-out warning");
    asked.length = 0;
    const loadsBeforeHostOut = signInLoads;
    button("Sign out").click();
    await wait(() => !dialog() && signInLoads > loadsBeforeHostOut, "host sign-out did not finish");
    check(asked.some(a => a.action === "sign_out" && a.agent === "codex" && !a.id), "wrong host sign_out payload: " + JSON.stringify(asked));

    // In Accounts, Manage has Sign out beside Remove for separate profile, and Remove keeps saying sign-in stays.
    const accRow = $('#agent-profiles .model-account-row[aria-label="Codex · Codex"]');
    check(accRow, "separate profile missing in Accounts");
    const moreBtns = [...accRow.querySelectorAll(".model-account-more button")].map(b => b.textContent);
    check(moreBtns.includes("Sign out") && moreBtns.includes("Remove"), "Manage missing Sign out beside Remove: " + moreBtns);
    button("Remove", accRow).click();
    await wait(modal, "Remove modal did not open");
    check(modal().innerText.includes("keeps the agent’s sign-in"), "Remove stopped saying sign-in stays");
    button("Cancel", modal()).click();
    await wait(() => !modal(), "Remove modal stayed open");
    asked.length = 0;
    const loadsBeforeProfileOut = signInLoads;
    button("Sign out", accRow).click();
    await wait(() => modal()?.innerText.includes("Sign out of “Codex”"), "Accounts Sign out confirmation missing");
    button("Sign out", modal()).click();
    await wait(() => !modal() && signInLoads > loadsBeforeProfileOut && !at("chatgpt")?.querySelector(".mark.ok"),
      "separate profile sign-out did not update list");
    check(asked.some(a => a.action === "sign_out" && a.id === profiles[0].id), "wrong profile sign_out payload");

    // Signing in after a sign-out through Codex takes the same account again and makes no "Codex 2".
    asked.length = 0;
    await wait(() => !$("#agent-profiles").inert, "the accounts do not come back");
    at("chatgpt").click();
    await wait(() => dialog() && button("Through Codex"), "ChatGPT sheet missing Through Codex");
    button("Through Codex").click();
    await wait(() => modal()?.innerText.includes("Sign in with Codex"), "no way back in to the account that was signed out");
    check(!asked.length && !$("#agent-profile-more"), "a new account instead of the one that is there");
    button("Cancel", modal()).click();
    await wait(() => !modal(), "the sign-in stayed open");

    // ChatGPT Eva's own browser sign-in: rejects untrusted URL + DELETEs, shows SSH sentence + DELETEs on close,
    // succeeds with required OpenAI sentences + Manage usage link + model pick to Chat, and signs out.
    at("chatgpt").click();
    await wait(() => dialog() && button("Sign in with your browser"), "ChatGPT sheet did not open for own sign-in");
    cgNext = "bad";
    button("Sign in with your browser").click();
    await wait(() => dialog()?.innerText.includes("unexpected sign-in address"), "untrusted URL was not rejected");
    await wait(() => cgDeletes.includes("wait-bad"), "untrusted sign-in was not DELETEd");
    check(!dialog().querySelector('a[href*="evil.example"]'), "evil URL rendered as link");

    cgNext = "ssh";
    button("Try again").click();
    await wait(() => dialog()?.querySelector('a[href="http://127.0.0.1:1455/start"]'), "loopback sign-in link missing");
    const sshLink = dialog().querySelector('a[href="http://127.0.0.1:1455/start"]');
    check(sshLink.target === "_blank" && sshLink.rel === "noopener noreferrer", "sign-in link missing safe target/rel");
    check(dialog().innerText.includes("ssh -L 1455:127.0.0.1:1455"), "SSH sentence missing when opened from another computer");
    checkFit();
    dialog().close();
    await wait(() => !dialog() && cgDeletes.includes("wait-ssh"), "closing sheet did not stop and DELETE pending sign-in");

    cgNext = "paste";
    at("chatgpt").click();
    await wait(() => dialog() && button("Sign in with your browser"), "ChatGPT sheet did not reopen");
    button("Sign in with your browser").click();
    await wait(() => dialog()?.querySelector('a[href="https://auth.openai.com/oauth/authorize?demo=1"]'), "OpenAI sign-in link missing");
    const authLink = dialog().querySelector('a[href="https://auth.openai.com/oauth/authorize?demo=1"]');
    check(authLink.target === "_blank" && authLink.rel === "noopener noreferrer", "OpenAI link missing safe target/rel");
    const pasted = dialog().querySelector("#chatgpt-return");
    check(pasted?.type === "password" && !dialog().innerText.includes("/oauth/authorize"), "private return box missing");
    for (const address of ["https://example.com/", "http://127.0.0.1:1455/auth/callback?code=example"]) {
      pasted.value = address;
      pasted.dispatchEvent(new Event("input", { bubbles: true }));
      button("Finish sign-in").click();
      check(!pasted.value && !dialog().innerText.includes(address), "address left on screen");
    }
    await wait(() => dialog()?.querySelector("#sign-in-model"), "ChatGPT model picker did not appear after sign-in");
    check(dialog().innerText.includes("Using ChatGPT plan"), "missing Using ChatGPT plan sentence");
    check(dialog().innerText.includes("counts towards your plan"), "missing OpenAI welcome sentence");
    const manageLink = dialog().querySelector('a[href="' + MANAGE + '"]');
    check(manageLink && manageLink.target === "_blank" && manageLink.rel === "noopener noreferrer", "missing Manage usage link");
    check(dialog().querySelector("#sign-in-model").value === "lane:cg_demo/gpt-demo", "wrong ChatGPT lane value");
    checkFit();
    button("Use this model").click();
    await wait(() => location.hash === "#/chat/eva/th-main" && $("#chat-model-picker") &&
      !$("#chat-composer-form").innerText.includes("unavailable"), "ChatGPT model did not open ready in Chat");

    location.hash = "#/models";
    await wait(() => at("chatgpt")?.querySelector(".mark.ok"), "Models did not show signed-in ChatGPT");
    at("chatgpt").click();
    await wait(() => dialog() && button("Choose a model") && button("Add another account"), "ChatGPT signed-in sheet incomplete");
    checkFit();
    button("Sign out").click();
    await wait(() => dialog()?.innerText.includes("Only Eva is signed out, here and at OpenAI."), "missing ChatGPT sign-out sentence");
    button("Sign out").click();
    await wait(() => !dialog() && cgSignOuts.some(o => o.account === "cg_demo"), "ChatGPT sign-out did not run");

    // ACP program sheet: not installed -> install command + link + Check again -> installed with /auth + preset + check + Use it.
    find("qwen");
    at("qwen").click();
    await wait(() => dialog() && button("Check again"), "Qwen not-installed sheet did not open");
    check(dialog().innerText.includes("Demo Qwen note before start."), "ACP note missing");
    check(dialog().querySelector(".cmd-code")?.textContent === "npm install -g @qwen-code/qwen-code@latest", "install command missing");
    check(dialog().querySelector('a[href="https://qwenlm.github.io/qwen-code-docs/en/users/quickstart/"][target="_blank"][rel="noopener noreferrer"]'), "install page link missing");
    check(!button("Use it"), "Use it shown when not installed");
    checkFit();

    asked.length = 0;
    qwenRecheckState = "not_checked";
    button("Check again").click();
    await wait(() => dialog() && button("Check the sign-in"), "Qwen did not switch to installed view");
    check(asked.some(a => a.action === "host" && a.agent === "qwen" && a.recheck === true), "wrong host recheck payload");
    check(dialog().querySelector(".cmd-code")?.textContent === "qwen", "login command missing");
    check(dialog().innerText.includes("Type /auth in it"), "missing inside /auth hint");
    const termLink = dialog().querySelector('a[href="#/terminal?preset=qwen-login"]');
    check(termLink, "missing terminal preset link");
    check(!/\bsigned in\b/i.test(dialog().innerText), "showed signed in when daemon did not say signed_in: " + dialog().innerText);
    check(Boolean(button("Use it")), "Use it missing when not checked");
    checkFit();

    qwenRecheckState = "signed_out";
    button("Check the sign-in").click();
    await wait(() => dialog()?.innerText.includes("not signed in") && !button("Use it"), "signed_out did not hide Use it");

    qwenRecheckState = "signed_in";
    button("Check the sign-in").click();
    await wait(() => dialog()?.innerText.includes("Qwen Code is signed in.") && button("Use it"), "signed_in did not enable Use it");
    // A program just installed may still be missing from Chat's earlier list.
    let releasePrograms;
    waitForPrograms = new Promise(resolve => { releasePrograms = resolve; });
    const useProgram = button("Use it");
    useProgram.click();
    check(useProgram.disabled && dialog()?.open, "Use it did not wait for the refreshed program list");
    releasePrograms();
    waitForPrograms = null;
    await wait(() => location.hash === "#/chat/eva/th-main" && $("#chat-model-picker")?.dataset.agent === "qwen" &&
      !$("#chat-composer-form").innerText.includes("unavailable"), "ACP Use it did not open ready in Chat");
    check($("#chat-model-picker").innerText.includes("Qwen Code") &&
      !$("#chat-model-picker").innerText.includes("qwen"), "ACP engine showed raw id in Chat: " + $("#chat-model-picker").innerText);

    location.hash = "#/models";
    await wait(() => at("chatgpt"), "did not return to Models after ACP Chat");

    // Address sheet: rejects key in address field, handles keyless choice and key-required flow.
    find("address");
    at("address").click();
    await wait(() => dialog()?.querySelector("#sign-in-address"), "address sheet did not open");
    const addrBox = () => dialog().querySelector("#sign-in-address");
    addrBox().value = secret;
    addrBox().dispatchEvent(new Event("input", { bubbles: true }));
    check(addrBox().type === "password", "key pasted into address box was not hidden");
    button("Check the address").click();
    await wait(() => dialog()?.innerText.includes("That looks like a key"), "key in address box not refused");
    check(addrBox().value === "" && noKey(), "key survived address refusal");
    addrBox().value = "https://open.example/v1";
    addrBox().dispatchEvent(new Event("input", { bubbles: true }));
    checkFit();
    button("Check the address").click();
    await wait(() => dialog() && button("It needs no key") && button("It wants a key for answers"), "keyless choice not offered");
    checkFit();
    button("It needs no key").click();
    await wait(() => dialog()?.querySelector("#sign-in-model"), "keyless model picker missing");
    dialog().querySelector("#sign-in-model").value = "open-2";
    const beforeKeyless = added.length;
    button("Use this model").click();
    await wait(() => added.length === beforeKeyless + 1 && !dialog(), "keyless address account not saved");
    check(added.at(-1).keyless === true && added.at(-1).base_url === "https://open.example/v1" &&
      added.at(-1).model === "open-2" && !("api_key" in added.at(-1)), "wrong keyless payload");

    at("address").click();
    await wait(() => dialog()?.querySelector("#sign-in-address"), "address sheet did not reopen");
    addrBox().value = "https://keyed.example/v1";
    button("Check the address").click();
    await wait(() => dialog()?.querySelector("#sign-in-key"), "keyed address did not ask for key");
    check(dialog().querySelector("#sign-in-key").type === "password", "address key field not hidden");
    dialog().querySelector("#sign-in-key").value = secret;
    button("Check the key").click();
    await wait(() => dialog()?.querySelector("#sign-in-model"), "keyed address model picker missing");
    check(checks.at(-1).id === "address" && checks.at(-1).address === "https://keyed.example/v1" && noKey(), "wrong address key check");
    const beforeKeyed = added.length;
    button("Use this model").click();
    await wait(() => added.length === beforeKeyed + 1 && !dialog(), "keyed address account not saved");
    check(added.at(-1).keyless === false && added.at(-1).api_key === secret && added.at(-1).base_url === "https://keyed.example/v1", "wrong keyed address payload");
    check(noKey(), "address key stayed on page");
    find("");

    // One that is not signed in gets the form that starts its own sign-in.
    asked.length = 0;
    at("claude").click();
    await wait(() => modal()?.innerText.includes("Sign in with Claude"), "no way to sign in to Claude");
    check(!asked.length, "a sign-in began without a yes");
    button("Cancel", modal()).click();

    // OpenRouter goes to its own browser form.
    at("openrouter").click();
    await wait(() => $("#models-add-wizard[open]")?.innerText.includes("OpenRouter"), "no form for OpenRouter");
    $("#models-add-wizard [aria-label=Close]").click();

    // Slow model-router still loads defaults before OpenRouter sheet opens,
    // and pasting a key in First steps hides it and opens openKey without leaking to the address.
    saved = [];
    connections = [];
    profiles = [];
    location.hash = "#/first-steps";
    await wait(() => $(".setup-path #models-sign-in:not([hidden])"), "the list is not in First steps");
    check($(".setup-path").firstElementChild === $("#models-sign-in"), "the list is not the first thing in First steps");
    checkFit();
    find(secret);
    check($("#sign-in-find").type === "password" && listed().join() === "take-key", "First steps Find did not hide key");
    at("take-key").click();
    await wait(dialog, "First steps take-key did not open openKey");
    check(!location.href.includes("made-up") && $("#sign-in-find").value === "", "First steps leaked key");
    button("Cancel").click();
    await wait(() => !dialog(), "First steps openKey stayed open");

    routerDelay = 160;
    at("openrouter").click();
    await wait(() => $("#models-add-wizard[open]")?.innerText.includes("OpenRouter"), "First steps did not open OpenRouter");
    check(!$("#models-add-wizard").innerText.includes("Couldn’t load defaults"), "OpenRouter opened without router defaults");
    check(!$("#wizard-provider-apply-all").disabled && $("#wizard-provider-apply-all").checked,
      "OpenRouter default checkbox not ready from First steps");
    checkFit();
    $("#models-add-wizard [aria-label=Close]").click();
    routerDelay = 0;

    location.hash = "#/first-steps";
    await wait(() => $(".setup-path #models-sign-in:not([hidden])"), "First steps does not come back");
    checkFit();
    find("groq");
    at("groq").click();
    await wait(() => $(".models-page") && dialog()?.innerText.includes("Groq"), "Models does not open the way that was taken");
    check(location.hash === "#/models?from=setup", "the way would open again: " + location.hash);
    button("Cancel").click();
    await wait(() => !dialog(), "Groq dialog stayed open");

    // First steps also links to the new rows (address, ACP, chatgpt).
    location.hash = "#/first-steps";
    await wait(() => $(".setup-path #models-sign-in:not([hidden])"), "First steps did not return for address");
    find("address");
    at("address").click();
    await wait(() => $(".models-page") && dialog()?.querySelector("#sign-in-address"), "First steps did not open Address on Models");
    check(location.hash === "#/models?from=setup", "address sign_in param not cleared: " + location.hash);
    button("Cancel").click();
    await wait(() => !dialog(), "Address dialog stayed open");

    location.hash = "#/first-steps";
    await wait(() => $(".setup-path #models-sign-in:not([hidden])"), "First steps did not return for qwen");
    find("qwen");
    at("qwen").click();
    await wait(() => $(".models-page") && dialog()?.innerText.includes("Qwen Code"), "First steps did not open ACP sheet on Models");
    button("Close").click();
    await wait(() => !dialog(), "Qwen dialog stayed open");
    return "ok";
  } finally {
    window.fetch = original;
  }
})()
