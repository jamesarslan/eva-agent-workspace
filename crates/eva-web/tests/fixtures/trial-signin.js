// The trial can reuse a port where an ordinary Eva was signed in earlier.
const $ = id => document.getElementById(id);
const key = "eva.session.token";
const token = "valid-demo-token";
const fromFile = "c".repeat(64);
const otherTrial = "e".repeat(64);
const wrong = "0123456789abcdef0123456789abcdef"; // Also a valid code on the mock pair server.
const check = (ok, label) => { if (!ok) throw new Error(label); };
async function waitFor(test, label) {
  for (let i = 0; i < 300; i++) {
    if (test()) return;
    await new Promise(resolve => setTimeout(resolve, 20));
  }
  throw new Error(label);
}

function checkStorage() {
  check(localStorage.getItem(key) === "old-browser" && sessionStorage.getItem(key) === "old-tab",
    "trial changed an ordinary sign-in");
  for (const text of [JSON.stringify(localStorage), JSON.stringify(sessionStorage), location.href, document.documentElement.outerHTML]) {
    check(![token, wrong, fromFile, otherTrial].some(v => text.includes(v)), "trial token left in storage, markup or address");
  }
}

function checkPage() {
  const view = $("signin-view");
  check($("signin-title").textContent === "Sign in to your Eva trial", "trial title");
  check(view.innerText.includes("secrets.env") && view.innerText.includes("Trial sign-in file"), "file instructions");
  check(!/eva setup|eva connect|stay signed in/i.test(view.innerText), "ordinary login guidance shown");
  check(!$("signin-cmd-host").childElementCount && $("signin-pair-connect").hidden, "command or pair control");
  check($("signin-remember-field").hidden && !$("signin-remember").checked, "remember choice");
  check(!$("signin-token").value && $("signin-token").type === "password", "input reset and masked");
  check(!$("signin-private-file").value && $("signin-token-toggle").hidden, "file name or reveal control left visible");
  check(document.documentElement.scrollWidth <= window.innerWidth + 1, "narrow screen overflow");
  checkStorage();
}

// `eva try` opens the page with a link that works once.
async function openLink(code) {
  location.hash = "#pair=" + code;
  await waitFor(() => !$("signin-pair-connect").hidden, "the link shows no button");
  check(!location.href.includes(code), "the code stays in the address");
  check($("signin-title").textContent === "Sign in to your Eva trial", "trial title with a link");
  check(!/eva connect|secrets\.env/.test($("signin-view").innerText), "the link asks for more than one press");
  $("signin-pair-connect").click();
}

async function selectFile(text, name = "secrets.env") {
  const field = $("signin-private-file");
  const files = new DataTransfer();
  files.items.add(new File([text], name));
  field.files = files.files;
  field.dispatchEvent(new Event("change"));
  await waitFor(() => !$("signin-submit").disabled, "file choice did not finish");
  check(!field.value && !field.files.length, "retained a private file reference");
}

async function dropFile(text, target, count = 1) {
  const data = new DataTransfer();
  for (let i = 0; i < count; ++i) data.items.add(new File([text], "secrets.env"));
  for (const type of ["dragover", "drop"]) {
    check(!target.dispatchEvent(new DragEvent(type, { bubbles: true, cancelable: true, dataTransfer: data })),
      "drop could open the private file");
  }
  await waitFor(() => !$("signin-submit").disabled, "drop did not finish");
  check(!$("signin-trial-file").classList.contains("is-over"), "drop zone not reset");
}

async function checkTrialFile() {
  const original = window.fetch;
  let credentialSent = false;
  let replaced = false;
  window.fetch = (url, opts) => {
    if (opts?.headers?.Authorization || opts?.body) credentialSent = true;
    if (replaced && url === "/api/health") {
      return Promise.resolve(Response.json({
        bind: location.host, trial: true, trial_file_id: "5".repeat(32), bearer_auth_enforced: true,
      }));
    }
    return original(url, opts);
  };
  const line = "EVA_API_BEARER_TOKEN=" + otherTrial + "\n";
  const marker = "# Eva trial " + "4".repeat(32) + "\n";
  try {
    for (const [body, name] of [
      [line], // An ordinary installation.
      [line + "# Eva trial " + "3".repeat(32) + "\n"],
      [line + marker, "private-example.env"],
      [line + marker + "EXTRA=example\n"],
      [line + marker + "x".repeat(256)],
    ]) {
      await selectFile(body, name);
      check($("signin-error").textContent.includes("this running trial"), "unrelated file accepted");
      check(!document.body.innerText.includes("private-example"), "selected filename was shown");
      checkPage();
    }
    await dropFile(line + marker, $("signin-token"));
    await dropFile(line + marker, $("signin-trial-file"), 2);
    await dropFile(line, $("signin-choose-file"));
    check(!credentialSent, "wrong target, extra or unrelated files produced a request");
    checkPage();
    replaced = true;
    await selectFile(line + marker);
    checkPage();
    check(!credentialSent, "sent a credential before checking the current trial");
  } finally {
    window.fetch = original;
  }
  const valid = "EVA_API_BEARER_TOKEN=" + fromFile + "\r\n" + marker.replace("\n", "\r\n");
  if (sessionStorage.getItem("trial-test-reload")) await dropFile(valid, $("signin-choose-file"));
  else await selectFile(valid);
}

const result = document.createElement("div");
result.id = "scenario-result";
result.hidden = true;
try {
  if (!sessionStorage.getItem("trial-test-reload")) {
    localStorage.setItem(key, "old-browser");
    sessionStorage.setItem(key, "old-tab");
  }
  await waitFor(() => !$("signin-view").hidden, "trial sign-in missing");
  if (!$("signin-pair-connect").hidden) $("signin-pair-cancel").click();
  checkPage();
  $("signin-token").value = "EVA_API_BEARER_TOKEN=" + token;
  $("signin-submit").click();
  check($("signin-error").textContent.includes("after the equals sign"), "whole line guidance");
  checkPage();
  $("signin-token-toggle").click();
  $("signin-token").value = wrong;
  $("signin-submit").click();
  await waitFor(() => $("signin-error").textContent.includes("trial token was not accepted"), "trial rejection");
  checkPage();
  $("signin-remember").checked = true; // Hidden control must have no effect.
  if (!location.search) {
    check(!$("signin-trial-file").hidden, "trial file option missing");
    await checkTrialFile();
  } else {
    check($("signin-trial-file").hidden, "URL hint enabled the file picker");
    $("signin-token").value = token;
    $("signin-submit").click();
  }
  await waitFor(() => $("signin-view").hidden, "successful trial login");
  checkStorage();
  if (!location.search) {
    await waitFor(() => !$("work-level-banner").hidden, "trial Turbo warning");
    check($("work-level-banner").innerText.includes("This trial is in Turbo"), "Turbo identified the wrong installation");
  }
  const { commandBox, factoryLevelBlock, errorWithCommand } = await import("/ui/components.js");
  for (const command of ["eva level turbo", "eva shortcut", "eva plugins add demo", " .\\eva.exe setup "]) {
    const box = commandBox(command);
    check(!box.querySelector("button") && !box.innerText.includes(command.trim()), "ordinary install command in trial");
  }
  check(commandBox("node --test").querySelector("button"), "unrelated command hidden");
  const denied = errorWithCommand("This needs Turbo. Run eva level turbo", "eva level turbo");
  check(!denied.textContent.includes("eva level turbo") && denied.textContent.includes("needs Turbo") &&
    !denied.textContent.includes("Run ") && !denied.querySelector("button"), "error offered an installed command");
  const gated = factoryLevelBlock({
    level: "safe", levels: [{id:"safe",factory_levels:["guarded"]}, {id:"turbo",factory_levels:["autonomous"]}],
  }, "autonomous");
  check(!gated.command && gated.text.includes("Turbo") && !gated.text.includes("eva level"), "factory trial safety guidance");
  document.querySelector(".chat-welcome-close, #first-steps-skip")?.click();
  if (!sessionStorage.getItem("trial-test-reload")) {
    sessionStorage.setItem("trial-test-reload", "1");
    window.location.reload();
    await new Promise(() => {});
  }
  $("signout-btn").click();
  await waitFor(() => !$("signin-view").hidden, "trial sign-out");
  checkPage();
  await openLink("f".repeat(32)); // A link that was used.
  await waitFor(() => $("signin-error").textContent.includes("Press Enter in the trial window"), "what to do about a used link");
  checkPage();
  await openLink(wrong);
  await waitFor(() => $("signin-view").hidden, "sign-in with the link");
  checkStorage();
  result.textContent = "PASS";
} catch (error) {
  result.textContent = "FAIL: " + error.message;
} finally {
  sessionStorage.removeItem("trial-test-reload");
  localStorage.removeItem(key);
  sessionStorage.removeItem(key);
  document.body.append(result);
}
