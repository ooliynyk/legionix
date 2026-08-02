#!/usr/bin/env node

import { spawn } from "node:child_process";
import { mkdtemp, rm } from "node:fs/promises";
import net from "node:net";
import { tmpdir } from "node:os";
import path from "node:path";
import process from "node:process";

const PAGE_CASES = [
  [0, "dashboard"],
  [1, "performance"],
  [2, "battery"],
  [3, "settings"],
  [4, "system"],
  [5, "graphics"],
];
const LANGUAGE_INDICES = [0, 1];
const FONT_SCALES = [0.7, 0.85, 1.0, 1.2, 1.4];
// Logical product viewports. The browser CSS viewport is this surface scaled
// by devicePixelRatio, matching Slint's web logical-coordinate contract.
const VIEWPORTS = [
  [780, 600],
  [780, 900],
  [980, 800],
  [1180, 600],
  [1180, 900],
];
const DEVICE_PIXEL_RATIOS = [1, 2];
const ACCESSIBLE_CONTROL_SCENARIOS = [
  { width: 780, height: 900, dpr: 2, languageIndex: 0, fontIndex: 4 },
  { width: 1180, height: 600, dpr: 1, languageIndex: 1, fontIndex: 1 },
];
const ACTUAL_CALLBACK_COVERAGE = new Set();
const ACTUAL_CONTROL_KINDS = new Set();
const INTERNAL_CALLBACKS = new Set([
  "set_page_hint",
  "refresh_attrs",
  "preview_preset",
]);
// A state-oriented explorer must remain bounded: it follows only controls
// disclosed by the preceding real action, and collapses identical semantic
// surfaces. This is intentionally a safety rail, not a coverage exemption.
// Performance legitimately exposes a large but finite set of independent
// toolbar, preset, fan and firmware routes. Keep exploration bounded against
// accidental state explosions while allowing the complete current surface.
const MAX_BRANCHES_PER_SURFACE = 160;
const REQUIRED_COVERAGE = ["callback", "navigation", "modal", "dgpu"];

function usage() {
  console.log(`Usage: scripts/audit-ui-preview.mjs [options]

Audit the hardware-free Legionix browser preview through Firefox WebDriver BiDi.
The preview server is external and is never stopped by this script.

Options:
  --url URL                 Preview URL (default: http://127.0.0.1:4173)
  --firefox PATH            Firefox executable (default: firefox)
  --headed                  Run Firefox with a visible window
  --route-only              Debug only the bounded real-control route explorer
  --callbacks-only          Debug only the named direct-callback contract
  --supplemental-only       Debug constrained popup/local/modal interaction checks
  --capability-only         Debug real wheel + capability fixture acceptance
  --responsive-only         Debug the responsive modal/dGPU fixture matrix
  --callback NAME           With --callbacks-only, run one named callback journey
  --route-start NUMBER      Start route-only exploration at the 1-based surface index
  --route-end NUMBER        End route-only exploration at the inclusive 1-based surface index
  --timeout-ms NUMBER       Per-operation timeout (default: 10000)
  --help                    Show this help

Start the preview separately with ./scripts/run-ui-preview.sh.`);
}

function parseArgs(argv) {
  const options = {
    url: "http://127.0.0.1:4173",
    firefox: "firefox",
    headless: true,
    routeOnly: false,
    callbacksOnly: false,
    supplementalOnly: false,
    capabilityOnly: false,
    responsiveOnly: false,
    callbackName: null,
    routeStart: 1,
    routeEnd: null,
    timeoutMs: 10_000,
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    const value = () => {
      index += 1;
      if (index >= argv.length) throw new Error(`${arg} requires a value`);
      return argv[index];
    };
    if (arg === "--url") options.url = value();
    else if (arg === "--firefox") options.firefox = value();
    else if (arg === "--timeout-ms") options.timeoutMs = Number(value());
    else if (arg === "--headed") options.headless = false;
    else if (arg === "--route-only") options.routeOnly = true;
    else if (arg === "--callbacks-only") options.callbacksOnly = true;
    else if (arg === "--supplemental-only") options.supplementalOnly = true;
    else if (arg === "--capability-only") options.capabilityOnly = true;
    else if (arg === "--responsive-only") options.responsiveOnly = true;
    else if (arg === "--callback") options.callbackName = value();
    else if (arg === "--route-start") options.routeStart = Number(value());
    else if (arg === "--route-end") options.routeEnd = Number(value());
    else if (arg === "--help" || arg === "-h") options.help = true;
    else throw new Error(`unknown option: ${arg}`);
  }
  if (!Number.isInteger(options.timeoutMs) || options.timeoutMs < 1_000) {
    throw new Error("--timeout-ms must be an integer of at least 1000");
  }
  if (!Number.isInteger(options.routeStart) || options.routeStart < 1) {
    throw new Error("--route-start must be a positive integer");
  }
  if (options.routeEnd !== null
      && (!Number.isInteger(options.routeEnd) || options.routeEnd < options.routeStart)) {
    throw new Error("--route-end must be an integer no smaller than --route-start");
  }
  if ([options.routeOnly, options.callbacksOnly, options.supplementalOnly,
    options.capabilityOnly, options.responsiveOnly]
    .filter(Boolean).length > 1) {
    throw new Error("--route-only, --callbacks-only, --supplemental-only, --capability-only and --responsive-only cannot be combined");
  }
  if (options.callbackName !== null && !options.callbacksOnly) {
    throw new Error("--callback requires --callbacks-only");
  }
  const url = new URL(options.url);
  if (!["http:", "https:"].includes(url.protocol)) {
    throw new Error("--url must use http or https");
  }
  options.url = url.href;
  return options;
}

function invariant(condition, message) {
  if (!condition) throw new Error(message);
}

function own(object, key) {
  return Object.prototype.hasOwnProperty.call(object, key);
}

function normalizeManifest(raw) {
  const cases = Array.isArray(raw) ? raw : raw?.cases;
  invariant(Array.isArray(cases), "legionixAudit.cases() must return an array or {cases: [...]}");
  invariant(cases.length > 0, "legionixAudit.cases() returned no semantic cases");
  return cases;
}

function validateCases(cases, advertisedActions) {
  invariant(Array.isArray(advertisedActions) && advertisedActions.length > 0,
    "legionixAudit.actions() must advertise at least one semantic action");
  invariant(advertisedActions.every((action) => typeof action === "string" && action.length > 0),
    "legionixAudit.actions() contains a malformed action name");

  const advertised = new Set(advertisedActions);
  invariant(advertised.size === advertisedActions.length,
    "legionixAudit.actions() contains duplicate action names");
  const ids = new Set();
  const coveredActions = new Set();
  const coverage = new Set();

  for (const [index, testCase] of cases.entries()) {
    const prefix = `semantic case ${index}`;
    invariant(testCase && typeof testCase === "object" && !Array.isArray(testCase),
      `${prefix} must be an object`);
    invariant(typeof testCase.id === "string" && testCase.id.length > 0,
      `${prefix} is missing a stable id`);
    invariant(!ids.has(testCase.id), `duplicate semantic case id: ${testCase.id}`);
    ids.add(testCase.id);

    invariant(Array.isArray(testCase.coverage) && testCase.coverage.length > 0,
      `${testCase.id}: coverage must be a non-empty array`);
    for (const flag of testCase.coverage) {
      invariant(typeof flag === "string" && flag.length > 0,
        `${testCase.id}: coverage contains a malformed flag`);
      coverage.add(flag);
    }

    const setup = testCase.setup ?? [];
    invariant(Array.isArray(setup), `${testCase.id}: setup must be an array`);
    for (const [setupIndex, step] of setup.entries()) {
      invariant(step && typeof step === "object" && typeof step.action === "string",
        `${testCase.id}: setup[${setupIndex}] must name an action`);
      invariant(advertised.has(step.action),
        `${testCase.id}: setup[${setupIndex}] uses unadvertised action ${step.action}`);
      invariant(step.args === undefined || (step.args && typeof step.args === "object" && !Array.isArray(step.args)),
        `${testCase.id}: setup[${setupIndex}].args must be an object`);
      coveredActions.add(step.action);
    }

    invariant(typeof testCase.action === "string" && testCase.action.length > 0,
      `${testCase.id}: action must be a non-empty string`);
    invariant(advertised.has(testCase.action),
      `${testCase.id}: action ${testCase.action} is not advertised by legionixAudit.actions()`);
    invariant(testCase.args === undefined || (testCase.args && typeof testCase.args === "object" && !Array.isArray(testCase.args)),
      `${testCase.id}: args must be an object`);
    coveredActions.add(testCase.action);

    const expect = testCase.expect;
    invariant(expect && typeof expect === "object" && !Array.isArray(expect),
      `${testCase.id}: expect must be an object`);
    invariant(typeof expect.ok === "boolean", `${testCase.id}: expect.ok must be boolean`);
    const observesCallback = own(expect, "callback") || own(expect, "intent");
    const observesState = typeof expect.statePath === "string" && own(expect, "equals");
    invariant(observesCallback || observesState,
      `${testCase.id}: expect must assert callback/intent or statePath/equals`);
    if (testCase.coverage.includes("callback")) {
      invariant(own(expect, "callback") && own(expect, "intent"),
        `${testCase.id}: callback coverage must assert both callback and intent`);
      invariant(typeof expect.callback === "string" && expect.callback.length > 0
          && typeof expect.intent === "string" && expect.intent.length > 0,
        `${testCase.id}: callback coverage cannot use null callback/intent expectations`);
    }
    if (own(expect, "statePath")) {
      invariant(typeof expect.statePath === "string" && expect.statePath.length > 0 && own(expect, "equals"),
        `${testCase.id}: statePath requires a non-empty path and equals value`);
    }
  }

  const missingActions = [...advertised].filter((action) => !coveredActions.has(action));
  invariant(missingActions.length === 0,
    `semantic cases do not cover advertised actions: ${missingActions.join(", ")}`);
  const missingCoverage = REQUIRED_COVERAGE.filter((flag) => !coverage.has(flag));
  invariant(missingCoverage.length === 0,
    `semantic cases omit required coverage flags: ${missingCoverage.join(", ")}`);
  return { ids: ids.size, actions: advertised.size, coverage: [...coverage].sort() };
}

async function freePort() {
  const server = net.createServer();
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", resolve);
  });
  const address = server.address();
  const port = address.port;
  await new Promise((resolve, reject) => server.close((error) => error ? reject(error) : resolve()));
  return port;
}

function boundedLog(stream, limit = 16_384) {
  let output = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    output = (output + chunk).slice(-limit);
  });
  return () => output;
}

async function waitForFirefox(port, child, timeoutMs, browserLog, spawnError) {
  const deadline = Date.now() + timeoutMs;
  while (Date.now() < deadline) {
    if (spawnError()) throw new Error(`could not start Firefox: ${spawnError().message}`);
    if (child.exitCode !== null) {
      throw new Error(`Firefox exited with ${child.exitCode}\n${browserLog()}`);
    }
    const connected = await new Promise((resolve) => {
      const socket = net.createConnection({ host: "127.0.0.1", port });
      socket.once("connect", () => { socket.destroy(); resolve(true); });
      socket.once("error", () => resolve(false));
      socket.setTimeout(200, () => { socket.destroy(); resolve(false); });
    });
    if (connected) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  throw new Error(`timed out waiting for Firefox WebDriver BiDi\n${browserLog()}`);
}

class BidiConnection {
  constructor(url, timeoutMs) {
    this.url = url;
    this.timeoutMs = timeoutMs;
    this.nextId = 1;
    this.pending = new Map();
    this.socket = null;
  }

  async connect() {
    this.socket = new WebSocket(this.url);
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error("timed out connecting to WebDriver BiDi")), this.timeoutMs);
      this.socket.addEventListener("open", () => {
        clearTimeout(timer);
        resolve();
      }, { once: true });
      this.socket.addEventListener("error", () => {
        clearTimeout(timer);
        reject(new Error("failed to connect to WebDriver BiDi"));
      }, { once: true });
    });
    this.socket.addEventListener("message", (event) => this.onMessage(event.data));
    this.socket.addEventListener("close", () => {
      for (const { reject, timer } of this.pending.values()) {
        clearTimeout(timer);
        reject(new Error("WebDriver BiDi connection closed"));
      }
      this.pending.clear();
    });
  }

  onMessage(data) {
    const message = JSON.parse(data);
    if (!own(message, "id") || !this.pending.has(message.id)) return;
    const pending = this.pending.get(message.id);
    this.pending.delete(message.id);
    clearTimeout(pending.timer);
    if (message.type === "error") {
      pending.reject(new Error(`BiDi ${message.error}: ${message.message}`));
    } else {
      pending.resolve(message.result);
    }
  }

  command(method, params = {}, timeoutMs = this.timeoutMs) {
    invariant(this.socket?.readyState === WebSocket.OPEN, "WebDriver BiDi is not connected");
    const id = this.nextId;
    this.nextId += 1;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(id);
        reject(new Error(`BiDi command timed out: ${method}`));
      }, timeoutMs);
      this.pending.set(id, { resolve, reject, timer });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }

  close() {
    if (this.socket && this.socket.readyState < WebSocket.CLOSING) this.socket.close();
  }
}

async function evaluateJson(bidi, context, expression, commandTimeoutMs = bidi.timeoutMs) {
  const response = await bidi.command("script.evaluate", {
    expression: `(async () => JSON.stringify(await (${expression})))()`,
    target: { context },
    awaitPromise: true,
    resultOwnership: "none",
  }, commandTimeoutMs);
  if (response.type === "exception") {
    throw new Error(`browser evaluation failed: ${response.exceptionDetails?.text ?? "unknown exception"}`);
  }
  invariant(response.result?.type === "string", "browser evaluation did not return JSON text");
  return JSON.parse(response.result.value);
}

async function waitForAuditState(
  bidi, context, predicateSource, timeoutMs, priorTreeFingerprint = null,
) {
  const deadline = Date.now() + timeoutMs;
  let snapshot = null;
  let stableCandidateFingerprint = null;
  const postTransitionPredicate = priorTreeFingerprint === null
    ? "true"
    : `treeFingerprint !== ${JSON.stringify(priorTreeFingerprint)}`;
  while (Date.now() < deadline) {
    snapshot = await evaluateJson(bidi, context, `(() => {
      const state = window.legionixAudit?.state?.();
      const canvas = document.querySelector("canvas");
      const rect = canvas?.getBoundingClientRect();
      const inventory = window.legionixAudit?.controls?.();
      const controls = inventory?.controls;
      const semanticTreeReady = inventory?.available === true
        && Array.isArray(controls)
        && controls.length > 0
        && controls.every((control) => control
          && typeof control.identity === "string" && control.identity.length > 0
          && typeof control.role === "string" && control.role !== "none"
          && control.visible === true
          && Number.isFinite(control.geometry?.width) && control.geometry.width > 0
          && Number.isFinite(control.geometry?.height) && control.geometry.height > 0);
      const treeFingerprint = semanticTreeReady
        ? JSON.stringify(controls.map((control) => [
          control.identity,
          control.role,
          control.label,
          control.accessible_id,
          control.enabled,
          control.selected,
          control.expanded,
          control.checked,
          control.value,
          control.geometry?.x,
          control.geometry?.y,
          control.geometry?.width,
          control.geometry?.height,
          control.actions,
        ]))
        : "";
      const transitioned = ${postTransitionPredicate};
      return { matches: Boolean(state?.ready && canvas && semanticTreeReady && transitioned && (${predicateSource})),
        state, inventory, semantic_tree_ready: semanticTreeReady,
        semantic_tree_transitioned: transitioned,
        semantic_tree_fingerprint: treeFingerprint,
        viewport: { width: innerWidth, height: innerHeight, dpr: devicePixelRatio },
        canvas: rect ? { width: rect.width, height: rect.height,
          backingWidth: canvas.width, backingHeight: canvas.height } : null };
    })()`);
    if (snapshot.matches
        && snapshot.semantic_tree_fingerprint === stableCandidateFingerprint) return snapshot;
    stableCandidateFingerprint = snapshot.matches ? snapshot.semantic_tree_fingerprint : null;
    await new Promise((resolve) => setTimeout(resolve, 25));
  }
  return { ...snapshot, timeout: true };
}

function pageNameFor(page) {
  const match = PAGE_CASES.find(([index]) => index === page);
  invariant(match, `unknown preview page ${page}`);
  return match[1];
}

function pageSemanticTreePredicate(page) {
  // The page state and page-local layout probe establish which production
  // page Slint rendered. At short logical heights a ScrollView can correctly
  // place the page-specific slider/switch/tab below its viewport, so requiring
  // that control in the active item tree would mistake valid scrolling for a
  // failed page transition. For non-baseline transitions the caller also
  // requires a changed, stable semantic-tree fingerprint.
  void page;
  return "controls.some((control) => control.enabled && Object.values(control.actions ?? {}).some(Boolean))";
}

function isResetBaselineState(page, languageIndex, fontIndex) {
  return page === 0 && languageIndex === 0 && fontIndex === 2;
}

function viewportPredicate(width, height, dpr) {
  const cssWidth = width * dpr;
  const cssHeight = height * dpr;
  return `innerWidth === ${cssWidth} && innerHeight === ${cssHeight}
    && Math.abs(devicePixelRatio - ${dpr}) < 0.01
    && Math.abs(rect.width - ${cssWidth}) <= 0.5 && Math.abs(rect.height - ${cssHeight}) <= 0.5
    && Math.abs(state.viewport.width - ${width}) <= 0.5
    && Math.abs(state.viewport.height - ${height}) <= 0.5`;
}

async function setLogicalViewport(bidi, context, width, height, dpr) {
  await bidi.command("browsingContext.setViewport", {
    context,
    viewport: { width: width * dpr, height: height * dpr },
    devicePixelRatio: dpr,
  });
}

async function waitForPageSemanticTree(
  bidi, context, page, languageIndex, fontIndex, scope, timeoutMs = bidi.timeoutMs,
  priorTreeFingerprint = null,
) {
  const pageName = pageNameFor(page);
  const snapshot = await waitForAuditState(bidi, context,
    `state.page === ${page}
      && state.page_name === ${JSON.stringify(pageName)}
      && state.language_index === ${languageIndex}
      && state.font_index === ${fontIndex}
      && Math.abs(state.text_scale - ${FONT_SCALES[fontIndex]}) < 0.001
      && state.pages?.[${JSON.stringify(pageName)}]?.layout_ok === true
      && state.pages?.[${JSON.stringify(pageName)}]?.horizontal_overflow === false
      && (${pageSemanticTreePredicate(page)})`, timeoutMs, priorTreeFingerprint);
  invariant(!snapshot.timeout,
    `${scope}: semantic tree did not settle on ${pageName}: ${JSON.stringify(snapshot)}`);
  return snapshot;
}

async function settledControlInventory(
  bidi, context, scope, predicateSource = "true", timeoutMs = bidi.timeoutMs,
  priorTreeFingerprint = null,
) {
  const snapshot = await waitForAuditState(
    bidi, context, predicateSource, timeoutMs, priorTreeFingerprint,
  );
  invariant(!snapshot.timeout,
    `${scope}: semantic control tree did not settle: ${JSON.stringify(snapshot)}`);
  return assertControlInventory(snapshot.inventory, scope);
}

function expectedOverlayStatePredicate(kind) {
  if (kind === "dgpu") return "state.dgpu_dialog?.visible === true";
  if (kind === "conflict") return "state.dialogs?.conflict_visible === true";
  if (kind === "preset_leave") return "state.dialogs?.preset_leave_visible === true";
  if (kind === "update") return "state.dialogs?.update_visible === true";
  // Clamp and installer do not intentionally duplicate their internal state
  // in the preview API. Their named fixture follows a fully observed reset,
  // so a newly materialized DialogShell is the semantic transition sentinel.
  return "true";
}

async function waitForOverlaySemanticTree(
  bidi, context, scope, expectedKind = null, timeoutMs = bidi.timeoutMs,
  priorTreeFingerprint = null,
) {
  return settledControlInventory(bidi, context, scope,
    `controls.some((control) => control.role === "groupbox"
      && (control.accessible_id === "dialog-shell"
        || control.accessible_id === "dgpu-consumers-dialog"))
      && (${expectedOverlayStatePredicate(expectedKind)})`, timeoutMs, priorTreeFingerprint);
}

function assertLayoutState(snapshot, page, pageName, languageIndex, fontIndex, width, height, dpr) {
  invariant(!snapshot.timeout,
    `Slint did not acknowledge ${pageName}/${languageIndex}/${fontIndex} at ${width}x${height}: ${JSON.stringify(snapshot)}`);
  const { state, viewport, canvas } = snapshot;
  invariant(state.page === page && state.page_name === pageName,
    `wrong Slint page acknowledgement: expected ${page}/${pageName}, got ${state.page}/${state.page_name}`);
  invariant(state.navigation_labels_fit === true,
    "navigation rail clipped a localized label");
  invariant(state.language_index === languageIndex, `${pageName}: language index was not acknowledged`);
  invariant(state.font_index === fontIndex, `${pageName}: font index was not acknowledged`);
  invariant(Math.abs(state.text_scale - FONT_SCALES[fontIndex]) < 0.001,
    `${pageName}: expected text scale ${FONT_SCALES[fontIndex]}, got ${state.text_scale}`);
  const cssWidth = width * dpr;
  const cssHeight = height * dpr;
  invariant(viewport.width === cssWidth && viewport.height === cssHeight,
    `Firefox CSS viewport mismatch: expected ${cssWidth}x${cssHeight}, got ${viewport.width}x${viewport.height}`);
  invariant(Math.abs(viewport.dpr - dpr) < 0.01,
    `Firefox DPR mismatch: expected ${dpr}, got ${viewport.dpr}`);
  invariant(Math.abs(canvas.width - cssWidth) <= 0.5 && Math.abs(canvas.height - cssHeight) <= 0.5,
    `canvas CSS size mismatch: expected ${cssWidth}x${cssHeight}, got ${canvas.width}x${canvas.height}`);
  invariant(canvas.backingWidth > 0 && canvas.backingHeight > 0, "canvas has no backing surface");
  // Firefox exposes a CSS-coordinate canvas backing surface for Slint's web
  // runtime even when `devicePixelRatio` is 2. Slint consumes that DPR itself
  // and reports the logical window as CSS/DPR below. Assert the observed
  // coordinate contract rather than inventing a DOM backing-store multiplier.
  invariant(Math.abs(canvas.backingWidth - canvas.width) <= 1
      && Math.abs(canvas.backingHeight - canvas.height) <= 1,
    `canvas backing surface ${canvas.backingWidth}x${canvas.backingHeight} does not match its CSS coordinate surface ${canvas.width}x${canvas.height}`);
  invariant(Math.abs(state.viewport.width - width) <= 0.5
      && Math.abs(state.viewport.height - height) <= 0.5,
    `Slint logical viewport ${state.viewport.width}x${state.viewport.height} did not acknowledge requested logical surface ${width}x${height} at DPR ${dpr}`);
  assertHorizontalContainment(snapshot.inventory.controls, width,
    `${pageName}/${languageIndex}/${fontIndex} ${width}x${height} DPR ${dpr}`);
  assertActionControlsDoNotOverlap(snapshot.inventory.controls,
    `${pageName}/${languageIndex}/${fontIndex} ${width}x${height} DPR ${dpr}`);

  const pageProbe = state.pages?.[pageName];
  invariant(pageProbe && typeof pageProbe === "object",
    `${pageName}: semantic state omitted the generic page layout probe`);
  invariant(pageProbe.layout_ok === true, `${pageName}: generic page layout audit failed`);
  invariant(pageProbe.horizontal_overflow === false,
    `${pageName}: generic page probe reported horizontal overflow`);
  for (const dimension of ["width", "height"]) {
    invariant(Number.isFinite(pageProbe.content?.[dimension]) && pageProbe.content[dimension] > 0,
      `${pageName}: invalid content ${dimension} in generic page probe`);
    invariant(Number.isFinite(pageProbe.viewport?.[dimension]) && pageProbe.viewport[dimension] > 0,
      `${pageName}: invalid viewport ${dimension} in generic page probe`);
  }
  invariant(pageProbe.content.width <= pageProbe.viewport.width + 0.5,
    `${pageName}: content width ${pageProbe.content.width} exceeds page viewport ${pageProbe.viewport.width}`);

  if (pageName === "dashboard") invariant(state.dashboard?.layout_ok === true, "Dashboard layout audit failed");
  if (pageName === "performance") invariant(state.performance?.layout_ok === true, "Performance layout audit failed");
  if (pageName === "settings") {
    invariant(state.settings?.layout_ok === true, "Settings layout audit failed");
    invariant(state.settings?.general_label_fits === true, "Settings General label overflowed");
    invariant(state.settings?.appearance_label_fits === true, "Settings Appearance label overflowed");
    invariant(state.settings?.icons_centered === true, "Settings tab icons are not centered");
  }
}

async function runLayoutMatrix(bidi, context, timeoutMs) {
  let count = 0;
  for (const [width, height] of VIEWPORTS) {
    for (const dpr of DEVICE_PIXEL_RATIOS) {
      await setLogicalViewport(bidi, context, width, height, dpr);
      for (const [page, pageName] of PAGE_CASES) {
        for (const languageIndex of LANGUAGE_INDICES) {
          for (let fontIndex = 0; fontIndex < FONT_SCALES.length; fontIndex += 1) {
          const resetSnapshot = await resetScenarioFixtures(bidi, context);
          const changed = await evaluateJson(bidi, context,
            `window.legionixAudit.setState(${page}, ${languageIndex}, ${fontIndex})`);
          invariant(changed === true, `setState rejected ${pageName}/${languageIndex}/${fontIndex}`);
          const predicate = `state.page === ${page} && state.language_index === ${languageIndex}
            && state.font_index === ${fontIndex}
            && (${viewportPredicate(width, height, dpr)})
            && state.pages?.[${JSON.stringify(pageName)}]?.layout_ok === true
            && state.pages?.[${JSON.stringify(pageName)}]?.horizontal_overflow === false
            && (${pageSemanticTreePredicate(page)})`;
          const snapshot = await waitForAuditState(
            bidi, context, predicate, timeoutMs,
            isResetBaselineState(page, languageIndex, fontIndex)
              ? null
              : resetSnapshot.semantic_tree_fingerprint,
          );
          assertLayoutState(snapshot, page, pageName, languageIndex, fontIndex, width, height, dpr);
          if (pageName === "settings") {
            for (const tab of [0, 1]) {
              const tabChanged = await evaluateJson(bidi, context,
                `window.legionixAudit.setSettingsTab(${tab})`);
              invariant(tabChanged === true, `setSettingsTab(${tab}) was rejected`);
              const tabState = await waitForAuditState(bidi, context,
                `state.settings?.active_tab === ${tab} && state.settings?.layout_ok === true`, timeoutMs);
              invariant(!tabState.timeout, `Settings tab ${tab} was not acknowledged`);
            }
          }
          count += 1;
          }
        }
      }
    }
  }
  return count;
}

async function auditAction(bidi, context, action, args) {
  return evaluateJson(bidi, context,
    `window.legionixAudit.action(${JSON.stringify(action)}, ${JSON.stringify(args ?? {})})`);
}

async function auditControlBridge(bidi, context) {
  const capabilities = await evaluateJson(bidi, context,
    `window.legionixAudit?.controlCapabilities?.() ?? null`);
  invariant(capabilities && typeof capabilities === "object",
    "preview omitted the browser control-audit capability report");
  invariant(capabilities.available === true
      && capabilities.coordinate_free === true
      && capabilities.actual_control_actions === true
      && capabilities.forced_disabled_actual_control_actions === true,
    `production-control audit bridge is unavailable: ${JSON.stringify(capabilities)}`);
  invariant(capabilities.legacy_action_api === "synthetic_callback_dispatch_only",
    "legacy callback dispatcher was not explicitly classified as synthetic-only");
  const forcedDisabledApi = await evaluateJson(bidi, context,
    `typeof window.legionixAudit?.forceActivateDisabledControl === "function"`);
  invariant(forcedDisabledApi === true,
    "preview omitted the audit-only forced disabled control action API");

  const inventory = await controlInventory(bidi, context);
  const controls = assertControlInventory(inventory, "initial control inventory");
  invariant(!controls.some((control) => control.role === "combobox"
      && control.actions?.set_value === true),
  "comboboxes advertise a writable accessibility value; selector choices must use expand → list-item");
  return { controls: inventory.controls.length, capabilities };
}

async function controlInventory(bidi, context) {
  return evaluateJson(bidi, context, `window.legionixAudit?.controls?.() ?? null`);
}

function assertControlInventory(inventory, scope) {
  invariant(inventory?.available === true && Array.isArray(inventory.controls),
    `${scope}: production-control inventory is unavailable: ${JSON.stringify(inventory)}`);
  invariant(inventory.controls.length > 0,
    `${scope}: production-control inventory is unexpectedly empty`);
  const identities = new Set();
  for (const [index, control] of inventory.controls.entries()) {
    invariant(control && typeof control === "object",
      `${scope}: control inventory item ${index} is malformed`);
    invariant(typeof control.identity === "string" && control.identity.length > 0,
      `${scope}: control inventory item ${index} has no stable identity`);
    invariant(!identities.has(control.identity),
      `${scope}: duplicate production-control identity: ${control.identity}`);
    identities.add(control.identity);
    invariant(typeof control.role === "string" && control.role !== "none",
      `${scope}: control ${control.identity} has no semantic role`);
    invariant((typeof control.label === "string" && control.label.length > 0)
        || (typeof control.accessible_id === "string" && control.accessible_id.length > 0),
    `${scope}: control ${control.identity} has neither label nor accessible id`);
    invariant(control.visible === true, `${scope}: control ${control.identity} is not visible`);
    invariant(typeof control.enabled === "boolean",
      `${scope}: control ${control.identity} omitted enabled state`);
    for (const dimension of ["width", "height"]) {
      invariant(Number.isFinite(control.geometry?.[dimension]) && control.geometry[dimension] > 0,
        `${scope}: control ${control.identity} has invalid ${dimension}`);
    }
  }
  return inventory.controls;
}

function supportedActionCount(control) {
  return Object.values(control.actions ?? {}).filter(Boolean).length;
}

function controlsOverlap(first, second) {
  const left = Math.max(first.geometry.x, second.geometry.x);
  const top = Math.max(first.geometry.y, second.geometry.y);
  const right = Math.min(
    first.geometry.x + first.geometry.width,
    second.geometry.x + second.geometry.width,
  );
  const bottom = Math.min(
    first.geometry.y + first.geometry.height,
    second.geometry.y + second.geometry.height,
  );
  return right - left > 1 && bottom - top > 1;
}

function assertActionControlsDoNotOverlap(controls, scope) {
  // Containers deliberately surround their children, but two independently
  // actionable leaves must never cover the same hit target. This catches the
  // class of responsive regressions that still has positive geometry and
  // therefore cannot be caught by width-only probes.
  // Disabled controls remain rendered hit targets. Include them here so a
  // busy-state/modal regression cannot hide a visual collision merely by
  // disabling the affected actions.
  const actionable = controls.filter((control) => supportedActionCount(control) > 0);
  for (let left = 0; left < actionable.length; left += 1) {
    for (let right = left + 1; right < actionable.length; right += 1) {
      invariant(!controlsOverlap(actionable[left], actionable[right]),
        `${scope}: semantic action controls overlap: ${actionable[left].role} ${JSON.stringify(actionable[left].label)} `
          + `[${actionable[left].accessible_id || actionable[left].element_id || actionable[left].identity}] and `
          + `${actionable[right].role} ${JSON.stringify(actionable[right].label)} `
          + `[${actionable[right].accessible_id || actionable[right].element_id || actionable[right].identity}]`);
    }
  }
}

function assertHorizontalContainment(controls, width, scope) {
  for (const control of controls) {
    invariant(control.geometry.x >= -0.5
        && control.geometry.x + control.geometry.width <= width + 0.5,
    `${scope}: ${control.role} ${JSON.stringify(control.label)} escapes horizontal viewport `
      + `(${control.geometry.x}, ${control.geometry.width}, viewport ${width})`);
  }
}

function assertViewportContainment(control, width, height, scope) {
  invariant(control.geometry.x >= -0.5
      && control.geometry.y >= -0.5
      && control.geometry.x + control.geometry.width <= width + 0.5
      && control.geometry.y + control.geometry.height <= height + 0.5,
  `${scope}: ${control.role} ${JSON.stringify(control.label)} escapes viewport `
    + `(${control.geometry.x}, ${control.geometry.y}, ${control.geometry.width}×${control.geometry.height}; ${width}×${height})`);
}

function enabledControls(controls, role, action = "default") {
  return controls.filter((control) => control.role === role
    && control.enabled === true && control.actions?.[action] === true);
}

async function activateControl(bidi, context, control, action = "default", value = "") {
  const result = await evaluateJson(bidi, context,
    `window.legionixAudit.activateControl(${JSON.stringify(control.identity)}, ${JSON.stringify(action)}, ${JSON.stringify(value)})`);
  invariant(result?.ok === true,
    `accessible ${action} failed for ${control.role} ${JSON.stringify(control.label)}: ${JSON.stringify(result)}`);
  invariant(result.dispatch === "actual_accessible_control_action",
    `control ${control.identity} did not use the actual accessibility action bridge`);
  // A combobox's current value is descriptive in Slint 1.17, not a writable
  // `set_value` contract. The dedicated slider assertion credits real value
  // setting only after it observes the domain callback.
  if (action !== "set_value") ACTUAL_CONTROL_KINDS.add(`${control.role}:${action}`);
  if (callbackAdvanced(result)) {
    ACTUAL_CALLBACK_COVERAGE.add(result.callback_trace.after.last_callback);
  }
  return result;
}

async function rawControlAction(bidi, context, control, action = "default", value = "") {
  return evaluateJson(bidi, context,
    `window.legionixAudit.activateControl(${JSON.stringify(control.identity)}, ${JSON.stringify(action)}, ${JSON.stringify(value)})`);
}

async function forceDisabledControlAction(bidi, context, control, action = "default", value = "") {
  return evaluateJson(bidi, context,
    `window.legionixAudit.forceActivateDisabledControl(${JSON.stringify(control.identity)}, ${JSON.stringify(action)}, ${JSON.stringify(value)})`);
}

function callbackAdvanced(result, expectedNames = null) {
  const before = result?.callback_trace?.before;
  const after = result?.callback_trace?.after;
  if (!before || !after || after.callback_count <= before.callback_count) return false;
  return expectedNames === null || expectedNames.includes(after.last_callback);
}

async function setControlState(bidi, context, page, languageIndex, fontIndex) {
  const resetSnapshot = await resetScenarioFixtures(bidi, context);
  const changed = await evaluateJson(bidi, context,
    `window.legionixAudit.setState(${page}, ${languageIndex}, ${fontIndex})`);
  invariant(changed === true, `could not prepare accessible controls for page ${page}`);
  return waitForPageSemanticTree(
    bidi, context, page, languageIndex, fontIndex,
    `accessible controls page ${page}`,
    bidi.timeoutMs,
    isResetBaselineState(page, languageIndex, fontIndex)
      ? null
      : resetSnapshot.semantic_tree_fingerprint,
  );
}

async function inventoryForPage(bidi, context, page, languageIndex, fontIndex, scope) {
  const snapshot = await setControlState(bidi, context, page, languageIndex, fontIndex);
  return assertControlInventory(snapshot.inventory, scope);
}

async function exerciseSelectorAndPopup(bidi, context, controls, scope) {
  const selector = enabledControls(controls, "combobox", "expand")[0];
  invariant(selector, `${scope}: no enabled accessible selector`);
  const expanded = await activateControl(bidi, context, selector, "expand");
  const popupControls = await settledControlInventory(bidi, context, `${scope} expanded popup`,
    `controls.some((control) => control.role === "list")
      && controls.some((control) => control.role === "list-item")`,
    bidi.timeoutMs, semanticTreeFingerprint(controls));
  const expandedSelector = popupControls.find((control) =>
    semanticSignature(control) === semanticSignature(selector));
  const options = enabledControls(popupControls, "list-item")
    .filter((control) => control.selected !== true);
  invariant(expandedSelector?.expanded === true || expanded.state_changed === true || options.length > 0,
    `${scope}: selector did not expose expanded state or popup options`);
  invariant(options.length > 0, `${scope}: expanded selector exposed no selectable popup option`);
  const popup = popupControls.find((control) => control.role === "list"
    && (control.label === selector.label || control.accessible_id.length > 0));
  invariant(popup, `${scope}: selector popup exposes no semantic list container`);
  const state = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  assertViewportContainment(popup, state.viewport.width, state.viewport.height,
    `${scope}: selector popup`);
  // Long categorical lists deliberately use a ScrollView. Off-viewport
  // alternatives are valid scroll content, not a popup overflow; the actual
  // option chosen in this journey must still be visible inside the viewport.
  const chosenOption = options[0];
  invariant(insideFrame(chosenOption, popup),
    `${scope}: chosen popup option ${JSON.stringify(chosenOption.label)} escapes its visible list`);
  const selected = await activateControl(bidi, context, chosenOption);
  invariant(callbackAdvanced(selected) || selected.state_changed === true,
    `${scope}: selecting a popup option produced no observable production transition`);
  const closedControls = await settledControlInventory(bidi, context, `${scope} closed popup`,
    `!controls.some((control) => control.role === "list"
      && control.label === ${JSON.stringify(popup.label)})`,
    bidi.timeoutMs, semanticTreeFingerprint(popupControls));
  invariant(!closedControls.some((control) => control.role === "list"
      && control.label === popup.label),
  `${scope}: selector popup remained semantically open after option selection`);
  return 2;
}

async function exerciseFirstCallbackControl(bidi, context, controls, role, callbacks, scope) {
  const candidates = controlDescriptors(enabledControls(controls, role));
  for (const descriptor of candidates) {
    const latest = assertControlInventory(
      await controlInventory(bidi, context), `${scope} before ${role} action`,
    );
    const control = findDescriptorControl(latest, descriptor);
    if (!control) continue;
    const result = await activateControl(bidi, context, control);
    if (callbackAdvanced(result, callbacks)) return 1;
    await settledControlInventory(bidi, context, `${scope} after ${role} action`);
  }
  throw new Error(`${scope}: no ${role} routed one of ${callbacks.join(", ")} through its real action`);
}

async function exercisePerformanceControls(bidi, context, controls, scope) {
  const slider = enabledControls(controls, "slider", "increment")[0];
  invariant(slider, `${scope}: no accessible performance slider`);
  const incremented = await activateControl(bidi, context, slider, "increment");
  invariant(callbackAdvanced(incremented, ["attr_edited", "firmware_profile_attr_edited"])
      || incremented.state_changed === true,
  `${scope}: performance slider increment produced no observable transition`);

  let refreshedControls = await settledControlInventory(
    bidi, context, `${scope} after slider action`,
  );
  const valueSlider = enabledControls(refreshedControls, "slider", "set_value")[0];
  invariant(valueSlider, `${scope}: no accessible performance slider setter`);
  const currentValue = Number.parseFloat(valueSlider.value);
  const setValue = Number.isFinite(currentValue) ? String(Math.round(currentValue) + 1) : "1";
  const valueSet = await activateControl(bidi, context, valueSlider, "set_value", setValue);
  invariant(callbackAdvanced(valueSet, [
    "attr_edited", "firmware_profile_attr_edited", "edit_fan_curve_point",
  ]) || valueSet.state_changed === true,
  `${scope}: performance slider set-value produced no observable transition`);
  // Unlike a combobox's advertised read-only value, this route is verified
  // above to have reached the production slider handler.
  ACTUAL_CONTROL_KINDS.add(`${valueSlider.role}:set_value`);
  refreshedControls = await settledControlInventory(
    bidi, context, `${scope} after slider set-value action`,
  );
  const decrementSlider = enabledControls(refreshedControls, "slider", "decrement")
    .find((control) => Number.parseFloat(control.value) > 1);
  invariant(decrementSlider, `${scope}: no decrementable production slider`);
  const decremented = await activateControl(bidi, context, decrementSlider, "decrement");
  invariant(callbackAdvanced(decremented, [
    "attr_edited", "firmware_profile_attr_edited", "edit_fan_curve_point",
  ]) || decremented.state_changed === true,
  `${scope}: performance slider decrement produced no observable transition`);
  refreshedControls = await settledControlInventory(
    bidi, context, `${scope} after slider decrement action`,
  );
  const colorTrigger = refreshedControls.find((control) =>
    control.accessible_id === "preset-tray-color-trigger"
      && control.enabled === true && control.actions?.default === true);
  invariant(colorTrigger,
    `${scope}: preset toolbar exposed no enabled tray-colour trigger`);
  await activateControl(bidi, context, colorTrigger);
  const pickerControls = await settledControlInventory(bidi, context, `${scope} tray-colour picker`,
    "controls.some((control) => control.role === 'radio-button'"
      + " && /^#[0-9A-F]{6}$/i.test(control.label))",
    bidi.timeoutMs, semanticTreeFingerprint(refreshedControls));
  const swatches = enabledControls(pickerControls, "radio-button")
    .filter((control) => /^#[0-9A-F]{6}$/i.test(control.label));
  invariant(swatches.length > 0, `${scope}: tray-colour picker exposed no semantic swatches`);
  invariant(swatches.some((control) => control.checked === false),
    `${scope}: tray-colour swatches expose no alternative checkable state`);
  invariant(swatches.every((control) => typeof control.checked === "boolean"),
    `${scope}: tray-colour swatches omit checked accessibility state`);
  const chosen = swatches.find((control) => control.checked === false);
  const selected = await activateControl(bidi, context, chosen);
  invariant(callbackAdvanced(selected, ["set_preset_tray_color"]),
    `${scope}: tray-colour swatch did not route the preset colour callback`);
  return 4;
}

async function exerciseSettingsControls(bidi, context, controls, scope) {
  const tabs = enabledControls(controls, "tab");
  invariant(tabs.length >= 2, `${scope}: settings tabs are not semantically available`);
  const tabResult = await activateControl(bidi, context, tabs.find((control) => control.selected !== true) ?? tabs[1]);
  invariant(tabResult.state_changed === true,
    `${scope}: settings tab action did not change the production tab state`);
  await settledControlInventory(bidi, context, `${scope} selected Settings tab`,
    "state.page === 3 && state.settings?.active_tab === 1");

  const reset = await evaluateJson(bidi, context, `window.legionixAudit.setSettingsTab(0)`);
  invariant(reset === true, `${scope}: could not restore the General fixture tab`);
  const general = await settledControlInventory(bidi, context, `${scope} General tab`,
    "state.page === 3 && state.settings?.active_tab === 0");
  const switchCount = await exerciseFirstCallbackControl(
    bidi, context, general, "switch", ["set_autostart", "set_auto_update"], scope,
  );
  return 1 + switchCount;
}

function semanticSignature(control) {
  return `${control.role}\u0000${control.label}`;
}

function semanticTreeFingerprint(controls) {
  return JSON.stringify(controls.map((control) => [
    control.identity,
    control.role,
    control.label,
    control.accessible_id,
    control.enabled,
    control.selected,
    control.expanded,
    control.checked,
    control.value,
    control.geometry?.x,
    control.geometry?.y,
    control.geometry?.width,
    control.geometry?.height,
    control.actions,
  ]));
}

function overlayStateFingerprint(state) {
  return JSON.stringify({
    page: state.page,
    callback_count: state.audit?.callback_count,
    last_callback: state.audit?.last_callback,
    dialogs: state.dialogs,
    dgpu_dialog: state.dgpu_dialog,
  });
}

function functionalStateFingerprint(state) {
  // A forced action can flush an already-pending layout pass. Geometry belongs
  // to that render settle, not to the attempted user intent, so exclude it
  // while retaining every modeled callback, selector, switch, page and modal
  // state that an erroneously accepted interaction could change.
  const {
    layout,
    pages,
    dialogs_layout,
    installer_log,
    ...functional
  } = state ?? {};
  return JSON.stringify(functional);
}

async function assertBackgroundBridgeBlocked(bidi, context, baseline, overlay, fixture) {
  const baselineControl = enabledControls(baseline, "button")
    .find((control) => control.identity.startsWith("accessible-id:")
      || control.identity.startsWith("element-id:"))
    ?? enabledControls(baseline, "button")[0];
  invariant(baselineControl,
    `${fixture.id}: underlying page exposes no representative background button`);
  const gatedControl = overlay.find((control) => control.identity === baselineControl.identity)
    ?? overlay.find((control) => semanticSignature(control) === semanticSignature(baselineControl));
  invariant(gatedControl,
    `${fixture.id}: representative background control disappeared from semantic inventory`);
  invariant(gatedControl.enabled === false,
    `${fixture.id}: representative background control is still reported enabled`);
  const before = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
  const result = await rawControlAction(bidi, context, gatedControl);
  invariant(result?.ok === false && result.error === "control is disabled",
    `${fixture.id}: disabled background action was not rejected by the actual bridge: ${JSON.stringify(result)}`);
  const forced = await forceDisabledControlAction(bidi, context, gatedControl);
  invariant(forced?.ok === true
      && forced.dispatch === "forced_actual_accessible_control_action",
  `${fixture.id}: audit-only forced disabled action did not reach the actual ElementHandle: ${JSON.stringify(forced)}`);
  invariant(forced.callback_trace?.before?.callback_count
        === forced.callback_trace?.after?.callback_count
      && forced.callback_trace?.before?.last_callback
        === forced.callback_trace?.after?.last_callback,
  `${fixture.id}: disabled foundation control emitted a callback or changed modeled state: ${JSON.stringify(forced)}`);
  const after = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
  invariant(functionalStateFingerprint(after) === functionalStateFingerprint(before),
  `${fixture.id}: forced disabled background action changed callback/page/overlay state: ${JSON.stringify({
    control: gatedControl,
    result,
    before,
    after,
  })}`);
}

async function exerciseModalFixture(
  bidi, context, kind, variant, page, languageIndex, fontIndex, scope,
) {
  const baseSnapshot = await setControlState(bidi, context, page, languageIndex, fontIndex);
  const baseline = assertControlInventory(baseSnapshot.inventory, `${scope} baseline`);
  const setup = await auditAction(bidi, context, "set_modal_fixture", {
    text: kind,
    secondaryText: variant,
  });
  invariant(setup?.ok === true, `${scope}: could not prepare ${kind}:${variant}`);
  const modal = await waitForOverlaySemanticTree(
    bidi, context, `${scope} ${kind}:${variant}`, kind, bidi.timeoutMs,
    baseSnapshot.semantic_tree_fingerprint,
  );
  const fixture = { id: `${scope} ${kind}:${variant}` };
  const frame = assertActiveOverlaySemantics(baseline, modal, fixture);
  await assertBackgroundBridgeBlocked(bidi, context, baseline, modal, fixture);
  const actions = enabledControls(modal, "button")
    .filter((control) => insideFrame(control, frame));
  invariant(actions.length > 0, `${scope}: ${kind}:${variant} exposed no accessible modal button`);
  const result = await activateControl(bidi, context, actions[0]);
  invariant(callbackAdvanced(result) || result.state_changed === true,
    `${scope}: ${kind}:${variant} modal button produced no observable transition`);
  return 1;
}

async function exerciseDgpuFixture(bidi, context, languageIndex, fontIndex, scope) {
  await setControlState(bidi, context, 5, languageIndex, fontIndex);
  const setup = await auditAction(bidi, context, "set_dgpu_fixture", { text: "populated" });
  invariant(setup?.ok === true, `${scope}: could not prepare populated dGPU fixture`);
  invariant(await evaluateJson(bidi, context,
    `window.legionixAudit.setDgpuDialog(false, 0)`) === true,
  `${scope}: could not hide dGPU dialog for its underlying-page baseline`);
  const baselineSnapshot = await waitForPageSemanticTree(
    bidi, context, 5, languageIndex, fontIndex, `${scope} dGPU underlying page`,
  );
  const baseline = assertControlInventory(baselineSnapshot.inventory, `${scope} dGPU underlying page`);
  invariant(await evaluateJson(bidi, context,
    `window.legionixAudit.setDgpuDialog(true, 0)`) === true,
  `${scope}: could not restore dGPU dialog fixture`);
  let controls = await waitForOverlaySemanticTree(
    bidi, context, `${scope} dGPU dialog`, "dgpu", bidi.timeoutMs,
    baselineSnapshot.semantic_tree_fingerprint,
  );
  const fixture = { id: `${scope} dGPU dialog` };
  assertActiveOverlaySemantics(baseline, controls, fixture);
  await assertBackgroundBridgeBlocked(bidi, context, baseline, controls, fixture);
  const tabs = enabledControls(controls, "tab");
  invariant(tabs.length >= 2, `${scope}: dGPU dialog tabs are not semantically available`);
  const systemTab = tabs.find((control) => control.selected !== true) ?? tabs[1];
  const switched = await activateControl(bidi, context, systemTab);
  invariant(switched.state_changed === true,
    `${scope}: dGPU system-holder tab did not change dialog state`);
  await waitForOverlaySemanticTree(bidi, context, `${scope} dGPU system-holder tab`, "dgpu");

  const userFixture = await evaluateJson(bidi, context, `window.legionixAudit.setDgpuDialog(true, 0)`);
  invariant(userFixture === true, `${scope}: could not restore dGPU user-app tab fixture`);
  controls = await waitForOverlaySemanticTree(bidi, context, `${scope} dGPU user tab`, "dgpu");
  const action = await exerciseFirstCallbackControl(
    bidi, context, controls, "button",
    ["open_dgpu_consumers_dialog", "refresh_dgpu_consumers_dialog", "copy_dgpu_consumer_command", "confirm_close_dgpu_consumer", "confirm_close_all_dgpu_consumers"],
    scope,
  );
  return 1 + action;
}

function findSameSemanticControl(controls, original, scope) {
  const matches = controls.filter((candidate) => candidate.identity === original.identity
    || (typeof original.accessible_id === "string" && original.accessible_id.length > 0
      && candidate.accessible_id === original.accessible_id)
    || (typeof original.element_id === "string" && original.element_id.length > 0
      && candidate.element_id === original.element_id));
  invariant(matches.length === 1,
    `${scope}: semantic control ${original.identity} disappeared, duplicated, or changed its stable element id`);
  const [control] = matches;
  invariant(control.role === original.role,
    `${scope}: semantic control ${original.identity} changed role from ${original.role} to ${control.role}`);
  return control;
}

function assertForcedDisabledNoop(result, before, after, beforeControl, afterControl, scope) {
  invariant(result?.ok === true
      && result.dispatch === "forced_actual_accessible_control_action",
  `${scope}: forced disabled action did not reach the actual ElementHandle: ${JSON.stringify(result)}`);
  invariant(result.callback_trace?.before?.callback_count
        === result.callback_trace?.after?.callback_count
      && result.callback_trace?.before?.last_callback
        === result.callback_trace?.after?.last_callback,
  `${scope}: disabled control emitted a callback or changed modeled state: ${JSON.stringify(result)}`);
  invariant(functionalStateFingerprint(after) === functionalStateFingerprint(before),
  `${scope}: forced disabled action changed callback/page/overlay state`);
  invariant(afterControl.value === beforeControl.value,
    `${scope}: forced disabled action changed the semantic input value`);
}

async function runModalInputGateRegressions(bidi, context) {
  const width = 1180;
  // This regression targets the real app-rule editor, which correctly lives
  // below the Settings fold after its cards size to their content. Use the
  // same legitimate large desktop surface as the direct-control suite so the
  // test reaches the production input rather than treating valid scrollable
  // content as a missing semantic control. The compact matrices separately
  // verify the Settings ScrollView geometry.
  const height = 2400;
  const dpr = 1;
  const languageIndex = 1;
  const fontIndex = 1;
  const scope = "modal input-gate regression";
  await setLogicalViewport(bidi, context, width, height, dpr);
  const viewportSnapshot = await waitForAuditState(
    bidi, context, viewportPredicate(width, height, dpr), bidi.timeoutMs,
  );
  invariant(!viewportSnapshot.timeout,
    `${scope}: viewport did not settle: ${JSON.stringify(viewportSnapshot)}`);

  // Settings: the app-rule LineEdit must remain semantically discoverable so
  // assistive technology can report it, yet the active modal must make both
  // normal and forced set-value paths harmless.
  const settingsSnapshot = await setControlState(bidi, context, 3, languageIndex, fontIndex);
  const settingsControls = assertControlInventory(settingsSnapshot.inventory, `${scope} Settings baseline`);
  const appRuleInput = settingsControls.find((control) =>
    control.accessible_id === "app-rule-pattern-input"
      && control.role === "text-input"
      && control.enabled === true && control.actions?.set_value === true);
  invariant(appRuleInput,
    `${scope}: Settings baseline exposes no enabled app-rule-pattern-input with set_value`);
  const modalSetup = await auditAction(bidi, context, "set_modal_fixture", {
    text: "update",
    secondaryText: "default",
  });
  invariant(modalSetup?.ok === true, `${scope}: could not prepare Settings modal fixture`);
  const settingsModalControls = await waitForOverlaySemanticTree(
    bidi, context, `${scope} Settings modal`, "update", bidi.timeoutMs,
    settingsSnapshot.semantic_tree_fingerprint,
  );
  assertActiveOverlaySemantics(settingsControls, settingsModalControls, {
    id: `${scope} Settings modal`,
  });
  const disabledAppRuleInput = findSameSemanticControl(
    settingsModalControls, appRuleInput, `${scope} Settings modal`,
  );
  invariant(disabledAppRuleInput.role === "text-input"
      && disabledAppRuleInput.enabled === false
      && disabledAppRuleInput.actions?.set_value === true,
  `${scope}: app-rule text input did not remain semantic and disabled behind modal: ${JSON.stringify(disabledAppRuleInput)}`);
  const beforeRejected = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
  const rejected = await rawControlAction(
    bidi, context, disabledAppRuleInput, "set_value", "must-not-apply",
  );
  invariant(rejected?.ok === false && rejected.error === "control is disabled",
    `${scope}: normal disabled app-rule set_value was not rejected: ${JSON.stringify(rejected)}`);
  const afterRejected = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
  invariant(overlayStateFingerprint(afterRejected) === overlayStateFingerprint(beforeRejected),
    `${scope}: rejected app-rule set_value changed callback/page/overlay state`);
  const forcedBefore = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
  const forced = await forceDisabledControlAction(
    bidi, context, disabledAppRuleInput, "set_value", "must-not-apply",
  );
  const afterForcedControls = await waitForOverlaySemanticTree(
    bidi, context, `${scope} Settings forced disabled input`, "update",
  );
  const afterForcedInput = findSameSemanticControl(
    afterForcedControls, appRuleInput, `${scope} Settings forced disabled input`,
  );
  const forcedAfter = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
  assertForcedDisabledNoop(
    forced, forcedBefore, forcedAfter, disabledAppRuleInput, afterForcedInput,
    `${scope} Settings app-rule set_value`,
  );

  // Performance: open the real popover through its production trigger, then
  // let the fixture-only modal setup take ownership. The detached PopupWindow
  // tree must close, not merely become visually obscured behind the modal.
  const performanceSnapshot = await setControlState(bidi, context, 1, languageIndex, fontIndex);
  const performanceControls = assertControlInventory(
    performanceSnapshot.inventory, `${scope} Performance baseline`,
  );
  const newPresetTrigger = performanceControls.find((control) =>
    control.accessible_id === "preset-new-trigger" && control.enabled === true
      && control.actions?.default === true);
  invariant(newPresetTrigger,
    `${scope}: Performance exposes no enabled preset-new production trigger`);
  await activateControl(bidi, context, newPresetTrigger);
  const popupControls = await settledControlInventory(bidi, context, `${scope} preset-new popup`,
    `controls.some((control) => control.role === "region"
        && control.accessible_id === "preset-new-form")
      && controls.some((control) => control.role === "text-input"
        && control.enabled === true && control.actions?.set_value === true)`,
    bidi.timeoutMs, performanceSnapshot.semantic_tree_fingerprint);
  const popupForm = popupControls.find((control) => control.role === "region"
    && control.accessible_id === "preset-new-form");
  invariant(popupForm, `${scope}: preset-new popup has no semantic form region`);
  const popupInput = popupControls.find((control) => control.role === "text-input"
    && control.accessible_id === "preset-new-name-input"
    && control.enabled === true && control.actions?.set_value === true);
  invariant(popupInput, `${scope}: preset-new popup has no enabled semantic input`);
  invariant(insideFrame(popupInput, popupForm),
    `${scope}: preset-new semantic input escapes its form bounds`);
  const performanceModalSetup = await auditAction(bidi, context, "set_modal_fixture", {
    text: "conflict",
    secondaryText: "default",
  });
  invariant(performanceModalSetup?.ok === true,
    `${scope}: could not prepare Performance modal fixture after real popup`);
  const performanceModalControls = await waitForOverlaySemanticTree(
    bidi, context, `${scope} Performance modal after preset popup`, "conflict", bidi.timeoutMs,
    semanticTreeFingerprint(popupControls),
  );
  assertActiveOverlaySemantics(performanceControls, performanceModalControls, {
    id: `${scope} Performance modal after preset popup`,
  });
  invariant(!performanceModalControls.some((control) => control.role === "region"
      && control.accessible_id === "preset-new-form"),
  `${scope}: preset-new semantic form remained open behind modal`);
  invariant(!performanceModalControls.some((control) =>
      control.accessible_id === "preset-new-name-input"),
  `${scope}: preset-new semantic input remained open behind modal`);
  await assertBackgroundBridgeBlocked(
    bidi, context, performanceControls, performanceModalControls,
    { id: `${scope} Performance modal after preset popup` },
  );
  return 2;
}

async function runAccessibleControlAcceptance(bidi, context) {
  let inventoryStates = 0;
  let realActions = 0;
  for (const scenario of ACCESSIBLE_CONTROL_SCENARIOS) {
    const { width, height, dpr, languageIndex, fontIndex } = scenario;
    await setLogicalViewport(bidi, context, width, height, dpr);
    const actualViewport = await evaluateJson(bidi, context,
      `({ width: innerWidth, height: innerHeight, dpr: devicePixelRatio })`);
    const cssWidth = width * dpr;
    const cssHeight = height * dpr;
    invariant(actualViewport.width === cssWidth && actualViewport.height === cssHeight
        && Math.abs(actualViewport.dpr - dpr) < 0.01,
    `accessible-control CSS viewport mismatch: expected ${cssWidth}x${cssHeight} DPR ${dpr}, got ${JSON.stringify(actualViewport)}`);
    const viewportSnapshot = await waitForAuditState(bidi, context,
      viewportPredicate(width, height, dpr), bidi.timeoutMs);
    invariant(!viewportSnapshot.timeout,
      `accessible-control canvas/Slint viewport did not settle at ${width}x${height} DPR ${dpr}: ${JSON.stringify(viewportSnapshot)}`);
    const suffix = `locale ${languageIndex}, scale ${FONT_SCALES[fontIndex]}, ${width}x${height}, DPR ${dpr}`;
    for (const [page, pageName] of PAGE_CASES) {
      const scope = `${pageName}, ${suffix}`;
      const controls = await inventoryForPage(bidi, context, page, languageIndex, fontIndex, scope);
      invariant(controls.some((control) => control.enabled && Object.values(control.actions ?? {}).some(Boolean)),
        `${scope}: page exposes no enabled accessible action`);
      inventoryStates += 1;
      if (pageName === "dashboard") {
        realActions += await exerciseSelectorAndPopup(bidi, context, controls, scope);
      } else if (pageName === "performance") {
        realActions += await exercisePerformanceControls(bidi, context, controls, scope);
      } else if (pageName === "battery") {
        realActions += await exerciseFirstCallbackControl(
          bidi, context, controls, "switch",
          ["set_conservation", "set_rapid_charge", "set_fn_lock", "set_usb_charging", "set_camera_privacy"],
          scope,
        );
      } else if (pageName === "settings") {
        realActions += await exerciseSettingsControls(bidi, context, controls, scope);
      } else if (pageName === "system") {
        const button = enabledControls(controls, "button")[0];
        invariant(button, `${scope}: system page exposes no accessible button`);
        await activateControl(bidi, context, button);
        realActions += 1;
      } else if (pageName === "graphics") {
        realActions += await exerciseSelectorAndPopup(bidi, context, controls, scope);
      }
    }

    for (const [kind, variant, page] of [
      ["conflict", "default", 1],
      ["clamp", "default", 1],
      ["preset_leave", "both", 1],
      ["update", "default", 3],
      ["installer", "success", 3],
    ]) {
      realActions += await exerciseModalFixture(
        bidi, context, kind, variant, page, languageIndex, fontIndex, suffix,
      );
    }
    realActions += await exerciseDgpuFixture(bidi, context, languageIndex, fontIndex, suffix);
  }
  await resetScenarioFixtures(bidi, context);
  return { inventoryStates, realActions };
}

function supportedAccessibleActions(control) {
  if (!control.enabled) return [];
  return advertisedAccessibleActions(control);
}

function advertisedAccessibleActions(control) {
  return ["default", "expand", "set_value", "increment", "decrement"]
    .filter((action) => control.actions?.[action] === true);
}

function controlDescriptors(controls) {
  const occurrences = new Map();
  const descriptors = [];
  for (const control of controls) {
    for (const action of supportedAccessibleActions(control)) {
      const key = `${semanticSignature(control)}\u0000${action}`;
      const occurrence = occurrences.get(key) ?? 0;
      occurrences.set(key, occurrence + 1);
      descriptors.push({
        signature: semanticSignature(control),
        occurrence,
        role: control.role,
        label: control.label,
        action,
      });
    }
  }
  return descriptors;
}

function findDescriptorControl(controls, descriptor) {
  return controls.filter((control) => semanticSignature(control) === descriptor.signature
    && supportedAccessibleActions(control).includes(descriptor.action))[descriptor.occurrence] ?? null;
}

async function prepareControlSurface(bidi, context, surface) {
  const resetSnapshot = await resetScenarioFixtures(bidi, context);
  const stateSet = await evaluateJson(bidi, context,
    `window.legionixAudit.setState(${surface.page ?? 0}, ${surface.languageIndex}, ${surface.fontIndex})`);
  invariant(stateSet === true, `${surface.name}: could not set base page fixture`);
  const baseSnapshot = await waitForPageSemanticTree(
    bidi, context, surface.page ?? 0, surface.languageIndex, surface.fontIndex,
    `${surface.name} base page`,
    bidi.timeoutMs,
    isResetBaselineState(surface.page ?? 0, surface.languageIndex, surface.fontIndex)
      ? null
      : resetSnapshot.semantic_tree_fingerprint,
  );
  if (surface.settingsTab !== undefined) {
    invariant(await evaluateJson(bidi, context,
      `window.legionixAudit.setSettingsTab(${surface.settingsTab})`) === true,
    `${surface.name}: could not set Settings tab fixture`);
    await settledControlInventory(bidi, context, `${surface.name} Settings tab`,
      `state.page === 3 && state.settings?.active_tab === ${surface.settingsTab}`);
  }
  if (surface.graphicsRecovery !== undefined) {
    const recoveryEnabling = surface.graphicsRecoveryEnabling === true;
    invariant(await evaluateJson(bidi, context,
      `window.legionixAudit.setGraphicsRecovery(${surface.graphicsRecovery}, ${recoveryEnabling})`) === true,
    `${surface.name}: could not set Graphics recovery fixture`);
    await settledControlInventory(bidi, context, `${surface.name} Graphics recovery`,
      `state.page === ${surface.page ?? 0}
        && state.graphics?.can_enable_discrete_graphics === ${surface.graphicsRecovery}
        && state.graphics?.discrete_graphics_enabling === ${recoveryEnabling}`);
  }
  if (surface.coverageFixture) {
    const result = await auditAction(bidi, context, "set_coverage_fixture", {
      text: surface.coverageFixture,
    });
    invariant(result?.ok === true, `${surface.name}: coverage fixture failed`);
    await settledControlInventory(bidi, context, `${surface.name} coverage fixture`,
      `state.page === ${surface.page ?? 0}`);
  }
  if (surface.modal) {
    const result = await auditAction(bidi, context, "set_modal_fixture", {
      text: surface.modal[0], secondaryText: surface.modal[1],
    });
    invariant(result?.ok === true, `${surface.name}: modal fixture failed`);
    await waitForOverlaySemanticTree(
      bidi, context, `${surface.name} modal fixture`, surface.modal[0], bidi.timeoutMs,
      baseSnapshot.semantic_tree_fingerprint,
    );
  }
  if (surface.dgpu) {
    const result = await auditAction(bidi, context, "set_dgpu_fixture", { text: surface.dgpu.variant });
    invariant(result?.ok === true, `${surface.name}: dGPU fixture failed`);
    invariant(await evaluateJson(bidi, context,
      `window.legionixAudit.setDgpuDialog(true, ${surface.dgpu.tab ?? 0})`) === true,
    `${surface.name}: could not select dGPU dialog tab`);
    if (surface.dgpu.mode !== undefined) {
      invariant(await evaluateJson(bidi, context,
        `window.legionixAudit.setDgpuDialogMode(${surface.dgpu.mode})`) === true,
      `${surface.name}: could not select dGPU disclosure fixture`);
    }
    await waitForOverlaySemanticTree(
      bidi, context, `${surface.name} dGPU fixture`, "dgpu", bidi.timeoutMs,
      baseSnapshot.semantic_tree_fingerprint,
    );
  }
}

async function activateDescriptor(bidi, context, controls, descriptor) {
  const control = findDescriptorControl(controls, descriptor);
  invariant(control, `accessible control disappeared: ${descriptor.role} ${JSON.stringify(descriptor.label)}`);
  const numericValue = Number.parseFloat(control.value);
  const value = descriptor.action !== "set_value" ? ""
    : ["slider", "spinbox"].includes(control.role) && Number.isFinite(numericValue)
      ? String(Math.round(numericValue) + 1)
      : "browser audit value";
  return activateControl(bidi, context, control, descriptor.action, value);
}

async function replayControlPath(bidi, context, surface, path) {
  await prepareControlSurface(bidi, context, surface);
  for (const descriptor of path) {
    const latest = assertControlInventory(
      await controlInventory(bidi, context), `${surface.name} replay`,
    );
    if (!findDescriptorControl(latest, descriptor)) return false;
    await activateDescriptor(bidi, context, latest, descriptor);
    await settledControlInventory(bidi, context, `${surface.name} replay after action`);
  }
  return true;
}

function isDiscoveryDescriptor(descriptor) {
  // `AppSelect` exposes its selected text as an accessibility value but has
  // no setter contract. Its actual route is expand → list-item; treating the
  // getter as a setter would falsely credit a no-op action.
  return !(descriptor.action === "set_value" && descriptor.role === "combobox");
}

function compactDiscoveryDescriptors(descriptors, controls) {
  let keptListItem = false;
  let keptRadioButton = false;
  return descriptors.filter((descriptor) => {
    if (!isDiscoveryDescriptor(descriptor)) return false;
    const control = findDescriptorControl(controls, descriptor);
    if (!control) return false;
    // Navigation has a dedicated six-route acceptance below. Replaying it
    // from every page/modal surface creates a page cross-product without
    // exposing a new callback route.
    if (control.element_id === "NavItem::ta") return false;
    // Slider semantics are covered by explicit increment/set-value probes;
    // walking all of their numeric points cannot reveal another callback.
    if (control.role === "slider") return false;
    // An expandable control's default action opens the same production popup
    // as `expand`. Prefer the explicit disclosure contract once.
    if (descriptor.action === "default" && control.actions?.expand === true) return false;
    if (control.role === "combobox" && descriptor.action !== "expand") return false;
    // A list presents alternative values for one selector callback. One
    // unselected item proves the route; choosing every option only repeats it.
    if (control.role === "list-item") {
      if (control.selected === true || keptListItem) return false;
      keptListItem = true;
    }
    // Palette swatches likewise share a single selection callback per
    // exposed picker state. A dedicated colour probe asserts checked state.
    if (control.role === "radio-button") {
      if (control.checked === true || keptRadioButton) return false;
      keptRadioButton = true;
    }
    // Only text inputs can turn a previously-disabled form submit control
    // into a real route. Other values are descriptive, not setters.
    if (descriptor.action === "set_value" && control.role !== "text-input") return false;
    return true;
  });
}

function discoveryDescriptors(controls) {
  return compactDiscoveryDescriptors(controlDescriptors(controls), controls);
}

function disclosureContainerKey(control) {
  if (!["list", "groupbox", "region", "radio-group"].includes(control.role)) return null;
  // Structural identity intentionally excludes localized labels. A language
  // switch refreshes every label on a page but does not expose a new branch.
  const id = control.accessible_id || control.element_id;
  // AppSelect's popup list is a true structural disclosure even on Slint
  // builds that do not project its implementation id. It exists only while
  // the popup is open, so its own accessible label is safe as a local key.
  if (control.role === "list" && control.label) return `${control.role}\u0000${control.label}`;
  return id ? `${control.role}\u0000${id}` : null;
}

function structuralDisclosureDescriptors(before, after) {
  const beforeContainers = new Set(before.map(disclosureContainerKey).filter(Boolean));
  const addedContainers = after.filter((control) => {
    const key = disclosureContainerKey(control);
    return key && !beforeContainers.has(key);
  });
  const disclosed = controlDescriptors(after).filter((descriptor) => {
    const control = findDescriptorControl(after, descriptor);
    return control && addedContainers.some((container) =>
      control.identity !== container.identity && insideFrame(control, container));
  });
  const beforeByIdentity = new Map(before.map((control) => [control.identity, control]));
  const newlyEnabled = controlDescriptors(after).filter((descriptor) => {
    const control = findDescriptorControl(after, descriptor);
    const previous = control && beforeByIdentity.get(control.identity);
    return control && previous?.enabled === false && control.enabled === true;
  });
  const seen = new Set();
  return compactDiscoveryDescriptors([...disclosed, ...newlyEnabled]
    .filter((descriptor) => {
      const key = `${descriptor.signature}\u0000${descriptor.occurrence}\u0000${descriptor.action}`;
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    }), after);
}

async function exploreAccessibleSurface(bidi, context, surface) {
  let underlyingBaseline = null;
  const hasOverlay = Boolean(surface.modal || surface.dgpu);
  if (hasOverlay || surface.coverageFixture) {
    const baseSurface = { ...surface };
    delete baseSurface.modal;
    delete baseSurface.dgpu;
    delete baseSurface.coverageFixture;
    await prepareControlSurface(bidi, context, baseSurface);
    underlyingBaseline = assertControlInventory(
      await controlInventory(bidi, context), `${surface.name} underlying page`,
    );
  }
  await prepareControlSurface(bidi, context, surface);
  const baseline = assertControlInventory(await controlInventory(bidi, context), surface.name);
  let candidates;
  const underlyingActionKeys = new Set((underlyingBaseline
    ? discoveryDescriptors(underlyingBaseline) : [])
    .map((descriptor) => `${descriptor.signature}\u0000${descriptor.action}`));
  if (hasOverlay) {
    const frame = baseline.find((control) => control.role === "groupbox"
      && ["dialog-shell", "dgpu-consumers-dialog"].includes(control.accessible_id));
    invariant(frame, `${surface.name}: active overlay exposes no semantic frame`);
    const modalControls = baseline.filter((control) =>
      control.identity !== frame.identity && insideFrame(control, frame));
    candidates = compactDiscoveryDescriptors(controlDescriptors(modalControls), modalControls)
      .filter((descriptor) =>
        !underlyingActionKeys.has(`${descriptor.signature}\u0000${descriptor.action}`));
  } else {
    candidates = discoveryDescriptors(baseline).filter((descriptor) =>
      !underlyingActionKeys.has(`${descriptor.signature}\u0000${descriptor.action}`));
  }
  // Explore semantic *states*, not every syntactic path. A large toolbar
  // contains many sibling controls; replaying all permutations of those
  // siblings is expensive but proves nothing new. We execute every genuine
  // action in a state, then descend only when it disclosed new actions, and
  // collapse paths that land on the same production accessibility tree.
  let actions = 0;
  const seenStates = new Set([semanticTreeFingerprint(baseline)]);
  const queue = [{
    path: [],
    candidates,
    depth: 0,
  }];
  while (queue.length > 0) {
    const node = queue.shift();
    for (const candidate of node.candidates) {
      invariant(actions < MAX_BRANCHES_PER_SURFACE,
        `${surface.name}: accessible action budget ${MAX_BRANCHES_PER_SURFACE} was exhausted`);
      if (!await replayControlPath(bidi, context, surface, node.path)) continue;
      const before = assertControlInventory(
        await controlInventory(bidi, context), `${surface.name} before branch action`,
      );
      if (!findDescriptorControl(before, candidate)) continue;
      const result = await activateDescriptor(bidi, context, before, candidate);
      actions += 1;
      if (actions % 10 === 0) {
        console.log(`${surface.name}: ${actions} real actions explored`);
      }
      const after = await settledControlInventory(
        bidi, context, `${surface.name} after branch action`,
      );
      // Each page owns its own root surface below. Do not turn navigation
      // into a cross-product of every page's controls.
      if (node.depth >= 4 || result.before?.page !== result.after?.page) continue;
      const disclosed = structuralDisclosureDescriptors(before, after);
      if (disclosed.length === 0) continue;
      const stateKey = semanticTreeFingerprint(after);
      if (seenStates.has(stateKey)) continue;
      seenStates.add(stateKey);
      queue.push({
        path: [...node.path, candidate],
        candidates: disclosed,
        depth: node.depth + 1,
      });
    }
  }
  return actions;
}

function toastBodyControl(controls, scope) {
  const close = controls.find((control) => control.accessible_id === "status-toast-close"
    && control.enabled === true && control.actions?.default === true);
  invariant(close, `${scope}: toast exposes no enabled dismiss control`);
  const body = controls.find((control) => control.accessible_id === "status-toast-action"
    && control.enabled === true && control.actions?.default === true);
  invariant(body, `${scope}: toast exposes no semantic message-body action`);
  return { body, close };
}

async function runToastAcceptance(bidi, context) {
  // Each prepared surface below resets the preceding modal-gate fixture. The
  // size matrix independently owns viewport acknowledgement; this acceptance
  // test owns only the three toast interaction routes.
  const base = {
    page: 0,
    languageIndex: 1,
    fontIndex: 1,
  };
  await prepareControlSurface(bidi, context, {
    ...base,
    name: "toast copy action",
    coverageFixture: "toast-copy",
  });
  let controls = assertControlInventory(await controlInventory(bidi, context), "toast copy action");
  let { body, close } = toastBodyControl(controls, "toast copy action");
  const copied = await activateControl(bidi, context, body);
  invariant(callbackAdvanced(copied, ["copy_status"]),
    "toast copy action did not reach the production copy callback");

  // Copy intentionally leaves the notification available. Dismiss that same
  // live toast to verify the real user sequence, without injecting another
  // fixture between the two controls.
  controls = assertControlInventory(await controlInventory(bidi, context), "toast dismiss action");
  ({ close } = toastBodyControl(controls, "toast dismiss action"));
  const dismissed = await activateControl(bidi, context, close);
  const withoutToast = await settledControlInventory(
    bidi, context, "toast dismiss action after close",
    "!controls.some((control) => control.accessible_id === 'status-toast-close')",
    bidi.timeoutMs, semanticTreeFingerprint(controls),
  );
  invariant(!withoutToast.some((control) => control.accessible_id === "status-toast-close"),
    "toast dismiss action left the toast in the production semantic tree");
  invariant(dismissed.ok === true, "toast dismiss action did not complete");

  await prepareControlSurface(bidi, context, {
    ...base,
    name: "toast open settings action",
    coverageFixture: "toast-settings",
  });
  controls = assertControlInventory(await controlInventory(bidi, context), "toast open settings action");
  ({ body } = toastBodyControl(controls, "toast open settings action"));
  const opened = await activateControl(bidi, context, body);
  invariant(opened.after?.page === 3 || opened.state_changed === true,
    "toast open-settings action did not route to Settings");
  await settledControlInventory(bidi, context, "toast open settings action after route",
    "state.page === 3 && state.page_name === 'settings'", bidi.timeoutMs,
    semanticTreeFingerprint(controls));
  return 3;
}

async function runStartupHardwareSyncAcceptance(bidi, context) {
  // Startup reconciliation is an independent, non-modal overlay. Exercise
  // its beginning, in-flight coexistence with a toast, and completion at
  // constrained and wide browser surfaces instead of treating the initial
  // fixture as if it represented every progress state.
  const scenarios = [
    {
      fixture: "startup-sync-start", progress: 0.1, toast: false,
      width: 780, height: 600, dpr: 2, languageIndex: 0, fontIndex: 4,
    },
    {
      fixture: "startup-sync-mid-toast", progress: 0.45, toast: true,
      width: 780, height: 600, dpr: 1, languageIndex: 1, fontIndex: 4,
    },
    {
      fixture: "startup-sync-complete", progress: 1, toast: false,
      width: 1920, height: 1080, dpr: 1, languageIndex: 1, fontIndex: 2,
    },
  ];
  for (const scenario of scenarios) {
    const scope = `startup hardware sync ${scenario.fixture}`;
    await setLogicalViewport(bidi, context, scenario.width, scenario.height, scenario.dpr);
    const viewport = await waitForAuditState(bidi, context,
      viewportPredicate(scenario.width, scenario.height, scenario.dpr), bidi.timeoutMs);
    invariant(!viewport.timeout, `${scope}: viewport did not settle`);
    await prepareControlSurface(bidi, context, {
      name: scope,
      page: 0,
      languageIndex: scenario.languageIndex,
      fontIndex: scenario.fontIndex,
      coverageFixture: scenario.fixture,
    });
    const snapshot = await waitForAuditState(bidi, context,
      `state.hardware_sync?.visible === true
        && Math.abs(state.hardware_sync.progress - ${scenario.progress}) < 0.001`,
      bidi.timeoutMs,
    );
    invariant(!snapshot.timeout,
      `${scope}: fixture did not publish expected hardware-sync state: ${JSON.stringify(snapshot.state.hardware_sync)}`);
    const controls = assertControlInventory(snapshot.inventory, scope);
    const overlay = controls.find((control) => control.role === "groupbox"
      && control.accessible_id === "hardware-sync-overlay");
    const progress = controls.find((control) => control.role === "progress-indicator"
      && control.accessible_id === "hardware-sync-progress");
    const detail = controls.find((control) => control.role === "text"
      && control.accessible_id === "hardware-sync-detail");
    invariant(overlay && progress && detail,
      `${scope}: startup overlay omitted semantic groupbox/detail/progress controls: ${JSON.stringify(controls)}`);
    invariant(overlay.label === snapshot.state.hardware_sync.title
        && progress.label === snapshot.state.hardware_sync.title
        && detail.label === snapshot.state.hardware_sync.detail
        && Math.abs(Number.parseFloat(progress.value) - scenario.progress) < 0.001,
    `${scope}: startup overlay semantics drifted from the product state: ${JSON.stringify({ overlay, detail, progress, state: snapshot.state.hardware_sync })}`);
    assertViewportContainment(overlay, scenario.width, scenario.height, `${scope}: overlay`);
    assertViewportContainment(detail, scenario.width, scenario.height, `${scope}: detail`);
    assertViewportContainment(progress, scenario.width, scenario.height, `${scope}: progress`);
    invariant(insideFrame(detail, overlay),
      `${scope}: detail control escapes startup overlay frame`);
    invariant(insideFrame(progress, overlay),
      `${scope}: progress control escapes startup overlay frame`);
    if (scenario.toast) {
      const { body, close } = toastBodyControl(controls, scope);
      const toastBottom = Math.max(
        body.geometry.y + body.geometry.height,
        close.geometry.y + close.geometry.height,
      );
      invariant(overlay.geometry.y >= toastBottom - 0.5,
        `${scope}: startup overlay overlaps the live toast: ${JSON.stringify({ overlay: overlay.geometry, body: body.geometry, close: close.geometry })}`);
    } else {
      invariant(!controls.some((control) => control.accessible_id === "status-toast-action"),
        `${scope}: startup-only state unexpectedly retained a toast action`);
    }
  }
  await resetScenarioFixtures(bidi, context);
  return scenarios.length;
}

async function runNavigationAcceptance(bidi, context) {
  const targets = [
    [0, "Dashboard"],
    [1, "Performance"],
    [5, "Graphics"],
    [3, "Settings"],
    [2, "Power & Battery"],
    [4, "System"],
  ];
  let actions = 0;
  for (const [targetPage, label] of targets) {
    const initialPage = targetPage === 0 ? 1 : 0;
    await prepareControlSurface(bidi, context, {
      name: `navigation ${label}`,
      page: initialPage,
      languageIndex: 1,
      fontIndex: 1,
    });
    const controls = assertControlInventory(
      await controlInventory(bidi, context), `navigation ${label}`,
    );
    const item = controls.find((control) => control.element_id === "NavItem::ta"
      && control.label === label && control.enabled === true && control.actions?.default === true);
    invariant(item, `navigation ${label}: no enabled semantic navigation control`);
    const result = await activateControl(bidi, context, item);
    invariant(result.after?.page === targetPage,
      `navigation ${label}: action did not route to page ${targetPage}`);
    await settledControlInventory(bidi, context, `navigation ${label} destination`,
      `state.page === ${targetPage} && state.page_name === ${JSON.stringify(pageNameFor(targetPage))}`,
      bidi.timeoutMs, semanticTreeFingerprint(controls));
    actions += 1;
  }
  return actions;
}

// The generic state explorer below is useful when diagnosing an unfamiliar
// semantic tree, but it intentionally coalesces equivalent branches.  That is
// the wrong oracle for a product contract: a new standalone control can be
// legitimate without opening a container, and several sibling buttons have
// distinct daemon callbacks.  These journeys name every direct callback and
// drive the final action through the real Slint accessibility bridge.
const ROUTE_LANGUAGE_INDEX = 1;
const ROUTE_FONT_INDEX = 1;

function routeSurface(page, extra = {}) {
  return {
    page,
    languageIndex: ROUTE_LANGUAGE_INDEX,
    fontIndex: ROUTE_FONT_INDEX,
    ...extra,
  };
}

function routeControlDescription(spec) {
  return JSON.stringify({
    id: spec.accessibleId,
    elementId: spec.elementId,
    role: spec.role,
    label: spec.label,
    labelPrefix: spec.labelPrefix,
    labelIncludes: spec.labelIncludes,
    action: spec.action ?? "default",
  });
}

function routeControlMatches(control, spec) {
  const action = spec.action ?? "default";
  return control.enabled === true
    && control.actions?.[action] === true
    && (spec.accessibleId === undefined || control.accessible_id === spec.accessibleId)
    && (spec.elementId === undefined || control.element_id === spec.elementId)
    && (spec.role === undefined || control.role === spec.role)
    && (spec.label === undefined || control.label === spec.label)
    && (spec.labelPrefix === undefined || control.label.startsWith(spec.labelPrefix))
    && (spec.labelIncludes === undefined || control.label.includes(spec.labelIncludes))
    && (spec.selected === undefined || control.selected === spec.selected)
    && (spec.checked === undefined || control.checked === spec.checked);
}

function routeControl(controls, spec, scope) {
  const matches = controls.filter((control) => routeControlMatches(control, spec));
  const occurrence = spec.occurrence ?? 0;
  invariant(matches.length > occurrence,
    `${scope}: no enabled production control matches ${routeControlDescription(spec)}; `
      + `candidates=${matches.map((control) => `${control.role}:${control.label}`).join(", ")}`);
  return matches[occurrence];
}

async function routeInventory(bidi, context, scope, predicate = "true", prior = null) {
  return settledControlInventory(bidi, context, scope, predicate, bidi.timeoutMs, prior);
}

function assertRouteCallback(result, callback, scope) {
  invariant(callbackAdvanced(result, [callback]),
    `${scope}: final accessible action did not invoke ${callback}: ${JSON.stringify(result?.callback_trace)}`);
}

async function routeAction(bidi, context, scope, spec, callback = null, value = "") {
  const controls = assertControlInventory(
    await controlInventory(bidi, context), `${scope} action inventory`,
  );
  const control = routeControl(controls, spec, scope);
  const result = await activateControl(bidi, context, control, spec.action ?? "default", value);
  if (callback !== null) assertRouteCallback(result, callback, scope);
  return { result, controls, control };
}

async function waitForRouteControl(bidi, context, scope, spec, prior = null) {
  const controls = await routeInventory(bidi, context, scope,
    `controls.some((control) => control.enabled === true
      && control.actions?.[${JSON.stringify(spec.action ?? "default")}] === true
      ${spec.accessibleId === undefined ? "" : `&& control.accessible_id === ${JSON.stringify(spec.accessibleId)}`}
      ${spec.role === undefined ? "" : `&& control.role === ${JSON.stringify(spec.role)}`}
      ${spec.label === undefined ? "" : `&& control.label === ${JSON.stringify(spec.label)}`}
      ${spec.labelPrefix === undefined ? "" : `&& control.label.startsWith(${JSON.stringify(spec.labelPrefix)})`}
      ${spec.labelIncludes === undefined ? "" : `&& control.label.includes(${JSON.stringify(spec.labelIncludes)})`})`,
    prior,
  );
  return routeControl(controls, spec, scope);
}

async function routeSelect(bidi, context, scope, selectorSpec, optionSpec, callback = null) {
  const expanded = await routeAction(bidi, context, `${scope} expand selector`, {
    ...selectorSpec,
    action: "expand",
  });
  const popupControls = await routeInventory(bidi, context, `${scope} selector options`,
    "controls.some((control) => control.role === 'list')"
      + " && controls.some((control) => control.role === 'list-item' && control.enabled === true)",
    semanticTreeFingerprint(expanded.controls),
  );
  const option = routeControl(popupControls, {
    role: "list-item",
    ...optionSpec,
    action: "default",
  }, scope);
  const list = popupControls.find((control) => control.role === "list"
    && (control.label === expanded.control.label || control.accessible_id.length > 0));
  invariant(list, `${scope}: selector exposes no semantic list container`);
  const state = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  assertViewportContainment(list, state.viewport.width, state.viewport.height,
    `${scope} selector popup`);
  // A model with more than six entries scrolls inside this list. Check the
  // real target, not every intentionally off-viewport row in its content.
  invariant(insideFrame(option, list),
    `${scope}: chosen selector option ${JSON.stringify(option.label)} escapes its visible popup`);
  const result = await activateControl(bidi, context, option);
  if (callback !== null) assertRouteCallback(result, callback, scope);
  return { result, controls: popupControls, option };
}

async function routeText(bidi, context, scope, spec, value) {
  const action = await routeAction(bidi, context, scope, {
    ...spec,
    action: "set_value",
  }, null, value);
  return routeInventory(bidi, context, `${scope} text settled`, "true",
    semanticTreeFingerprint(action.controls));
}

async function routeCase(bidi, context, testCase) {
  const scope = `direct route ${testCase.callback}`;
  await prepareControlSurface(bidi, context, {
    name: scope,
    ...testCase.surface,
  });
  await testCase.run({ bidi, context, scope });
  invariant(ACTUAL_CALLBACK_COVERAGE.has(testCase.callback),
    `${scope}: route completed without adding callback coverage`);
}

function directCallbackCases() {
  const button = (label) => ({ role: "button", label });
  const switchControl = (label) => ({ role: "switch", label });
  const combobox = (label) => ({ role: "combobox", label });
  const modalButton = (label) => ({ role: "button", label });
  const populatedDgpuKey = "preview-browser-18421-933281";

  return [
    {
      callback: "open_logs",
      surface: routeSurface(0),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Export diagnostics bundle"), "open_logs",
      ),
    },
    {
      callback: "copy_status",
      surface: routeSurface(0, { coverageFixture: "toast-copy" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { ...button("Copy"), accessibleId: "status-toast-action" },
        "copy_status",
      ),
    },
    {
      callback: "copy_sysinfo_row",
      surface: routeSurface(4),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { role: "button", labelPrefix: "Model: Lenovo Legion Pro 7" },
        "copy_sysinfo_row",
      ),
    },
    {
      callback: "copy_sysinfo_all",
      surface: routeSurface(4),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Copy all"), "copy_sysinfo_all",
      ),
    },
    {
      callback: "set_profile",
      surface: routeSurface(0),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope,
        { role: "combobox", accessibleId: "global-profile-selector" },
        { label: "Balanced" }, "set_profile",
      ),
    },
    {
      callback: "apply_stored_preset",
      surface: routeSurface(0),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Active preset"), { label: "Quiet Evening" },
        "apply_stored_preset",
      ),
    },
    ...[
      ["set_conservation", "Conservation mode"],
      ["set_rapid_charge", "Rapid Charge"],
      ["set_fn_lock", "Fn Lock"],
      ["set_usb_charging", "Always-on USB"],
      ["set_camera_privacy", "Camera Privacy"],
    ].map(([callback, label]) => ({
      callback,
      surface: routeSurface(0),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, switchControl(label), callback,
      ),
    })),
    {
      callback: "set_profile_on_ac",
      surface: routeSurface(2),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Power mode on AC"), { label: "Performance" },
        "set_profile_on_ac",
      ),
    },
    {
      callback: "set_preset_on_ac",
      surface: routeSurface(2),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Power mode on AC — Active preset"),
        { label: "Quiet Evening" }, "set_preset_on_ac",
      ),
    },
    {
      callback: "set_profile_on_battery",
      surface: routeSurface(2),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Power mode on battery"), { label: "Custom" },
        "set_profile_on_battery",
      ),
    },
    {
      callback: "set_preset_on_battery",
      surface: routeSurface(2),
      run: async ({ bidi, context, scope }) => {
        const selected = await routeSelect(
          bidi, context, `${scope} choose Custom`, combobox("Power mode on battery"),
          { label: "Custom" }, "set_profile_on_battery",
        );
        await waitForRouteControl(bidi, context, `${scope} preset selector`,
          combobox("Power mode on battery — Active preset"),
          semanticTreeFingerprint(selected.controls));
        await routeSelect(
          bidi, context, scope, combobox("Power mode on battery — Active preset"),
          { label: "Quiet Evening" }, "set_preset_on_battery",
        );
      },
    },
    {
      callback: "set_auto_update",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, switchControl("Check automatically"), "set_auto_update",
      ),
    },
    {
      callback: "set_update_check_interval",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Check interval"), { label: "12 h" },
        "set_update_check_interval",
      ),
    },
    {
      callback: "check_updates",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Check now"), "check_updates",
      ),
    },
    {
      callback: "set_autostart",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, switchControl("Start on login"), "set_autostart",
      ),
    },
    {
      callback: "set_language",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Language"), { label: "Українська" },
        "set_language",
      ),
    },
    {
      callback: "set_dashboard_refresh_interval",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("Dashboard refresh"), { label: "1 s" },
        "set_dashboard_refresh_interval",
      ),
    },
    {
      callback: "add_app_rule",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => {
        await routeText(bidi, context, `${scope} pattern`,
          { role: "text-input", accessibleId: "app-rule-pattern-input" }, "browser-audit");
        await routeAction(bidi, context, scope, button("Add"), "add_app_rule");
      },
    },
    {
      callback: "remove_app_rule",
      surface: routeSurface(3),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { role: "button", accessibleId: "app-rule-remove-0" }, "remove_app_rule",
      ),
    },
    {
      callback: "apply_update",
      surface: routeSurface(3, { coverageFixture: "settings-actions" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Update now"), "apply_update",
      ),
    },
    {
      callback: "open_tray_extension_page",
      surface: routeSurface(3, { coverageFixture: "settings-actions" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Install extension"), "open_tray_extension_page",
      ),
    },
    ...[
      ["set_theme", "Theme", "Dark"],
      ["set_font_scale", "Font size", "Large"],
      ["set_tray_icon_style", "Tray icon style", "Large temperature"],
    ].map(([callback, selectorLabel, optionLabel]) => ({
      callback,
      surface: routeSurface(3, { settingsTab: 1 }),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox(selectorLabel), { label: optionLabel }, callback,
      ),
    })),
    {
      callback: "attr_edited",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { role: "slider", label: "Sustained CPU power limit (PL1)", action: "increment" },
        "attr_edited",
      ),
    },
    {
      callback: "firmware_profile_attr_edited",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { role: "slider", label: "Performance · Peak CPU power limit", action: "increment" },
        "firmware_profile_attr_edited",
      ),
    },
    {
      callback: "apply_firmware_profile_attrs",
      surface: routeSurface(1, { coverageFixture: "performance-firmware" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Apply firmware profile changes"),
        "apply_firmware_profile_attrs",
      ),
    },
    {
      callback: "reset_changes",
      surface: routeSurface(1, { coverageFixture: "performance-reset" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Discard changes"), "reset_changes",
      ),
    },
    {
      callback: "apply_preset",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { role: "button", labelPrefix: "Apply selected preset to the device:" },
        "apply_preset",
      ),
    },
    {
      callback: "apply_save_preset",
      surface: routeSurface(1, { modal: ["preset_leave", "both"] }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, modalButton("Apply and save"), "apply_save_preset",
      ),
    },
    {
      callback: "save_preset",
      surface: routeSurface(1, { coverageFixture: "performance-reset" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, { role: "button", labelPrefix: "Save changes:" }, "save_preset",
      ),
    },
    {
      callback: "create_preset",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const opened = await routeAction(bidi, context, `${scope} open`, {
          role: "button", accessibleId: "preset-new-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} form`,
          { role: "text-input", accessibleId: "preset-new-name-input", action: "set_value" },
          semanticTreeFingerprint(opened.controls));
        await routeText(bidi, context, `${scope} name`,
          { role: "text-input", accessibleId: "preset-new-name-input" }, "Browser audit preset");
        await routeAction(bidi, context, scope, button("Create"), "create_preset");
      },
    },
    {
      callback: "clone_preset",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const menu = await routeAction(bidi, context, `${scope} menu`, {
          role: "button", accessibleId: "preset-actions-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} clone trigger`,
          { role: "button", accessibleId: "preset-clone-trigger" },
          semanticTreeFingerprint(menu.controls));
        const opened = await routeAction(bidi, context, `${scope} open clone`, {
          role: "button", accessibleId: "preset-clone-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} clone form`,
          { role: "text-input", label: "Name for the copy", action: "set_value" },
          semanticTreeFingerprint(opened.controls));
        await routeText(bidi, context, `${scope} clone name`,
          { role: "text-input", label: "Name for the copy" }, "Browser audit clone");
        await routeAction(bidi, context, scope, button("Clone"), "clone_preset");
      },
    },
    {
      callback: "rename_preset",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const menu = await routeAction(bidi, context, `${scope} menu`, {
          role: "button", accessibleId: "preset-actions-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} rename trigger`,
          { role: "button", accessibleId: "preset-rename-trigger" },
          semanticTreeFingerprint(menu.controls));
        const opened = await routeAction(bidi, context, `${scope} open rename`, {
          role: "button", accessibleId: "preset-rename-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} rename form`,
          { role: "text-input", label: "New preset name", action: "set_value" },
          semanticTreeFingerprint(opened.controls));
        await routeText(bidi, context, `${scope} rename value`,
          { role: "text-input", label: "New preset name" }, "Browser audit rename");
        await routeAction(bidi, context, scope, button("Rename"), "rename_preset");
      },
    },
    {
      callback: "set_preset_tray_color",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const opened = await routeAction(bidi, context, `${scope} open picker`, {
          role: "button", accessibleId: "preset-tray-color-trigger",
        });
        const swatch = await waitForRouteControl(bidi, context, `${scope} swatches`, {
          role: "radio-button", checked: false,
        }, semanticTreeFingerprint(opened.controls));
        const result = await activateControl(bidi, context, swatch);
        assertRouteCallback(result, "set_preset_tray_color", scope);
      },
    },
    {
      callback: "load_preset_source",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const menu = await routeAction(bidi, context, `${scope} menu`, {
          role: "button", accessibleId: "preset-actions-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} source trigger`,
          { role: "button", accessibleId: "preset-source-trigger" },
          semanticTreeFingerprint(menu.controls));
        const opened = await routeAction(bidi, context, `${scope} source popup`, {
          role: "button", accessibleId: "preset-source-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} source selector`,
          combobox("Performance parameters"), semanticTreeFingerprint(opened.controls));
        await routeSelect(bidi, context, scope, combobox("Performance parameters"),
          { label: "Balanced · verified" }, "load_preset_source");
      },
    },
    ...[
      ["export_preset", "Export…"],
      ["import_file", "Import from file…"],
      ["import_llt", "Import from LLT backup…"],
      ["export_all_presets", "Export all…"],
      ["delete_preset", "Delete"],
    ].map(([callback, label]) => ({
      callback,
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const menu = await routeAction(bidi, context, `${scope} menu`, {
          role: "button", accessibleId: "preset-actions-trigger",
        });
        await waitForRouteControl(bidi, context, `${scope} action`, button(label),
          semanticTreeFingerprint(menu.controls));
        await routeAction(bidi, context, scope, button(label), callback);
      },
    })),
    {
      callback: "edit_fan_curve_point",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope,
        { role: "slider", label: "Curve point #1", action: "increment" },
        "edit_fan_curve_point",
      ),
    },
    {
      callback: "set_fan_curve",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => {
        const edited = await routeAction(bidi, context, `${scope} edit point`, {
          role: "slider", label: "Curve point #1", action: "increment",
        }, "edit_fan_curve_point");
        await waitForRouteControl(bidi, context, `${scope} apply enabled`,
          button("Apply fan curve"), semanticTreeFingerprint(edited.controls));
        await routeAction(bidi, context, scope, button("Apply fan curve"), "set_fan_curve");
      },
    },
    {
      callback: "reset_fan_curve",
      surface: routeSurface(1),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Use starter curve"), "reset_fan_curve",
      ),
    },
    ...[
      ["conflict_overwrite", "Overwrite"],
      ["conflict_rename", "Rename"],
      ["conflict_skip", "Skip"],
    ].map(([callback, label]) => ({
      callback,
      surface: routeSurface(1, { modal: ["conflict", "default"] }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, modalButton(label), callback,
      ),
    })),
    ...[
      ["install_update_now", "Update now"],
      ["install_update_later", "Later"],
    ].map(([callback, label]) => ({
      callback,
      surface: routeSurface(3, { modal: ["update", "default"] }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, modalButton(label), callback,
      ),
    })),
    ...[
      ["clamp_apply", "Apply only"],
      ["clamp_apply_save", "Apply and update preset"],
      ["clamp_cancel", "Cancel"],
    ].map(([callback, label]) => ({
      callback,
      surface: routeSurface(1, { modal: ["clamp", "default"] }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, modalButton(label), callback,
      ),
    })),
    ...[
      ["installer_copy_log", "Copy log"],
      ["installer_restart_now", "Restart legionix now"],
      ["installer_close", "Restart later"],
    ].map(([callback, label]) => ({
      callback,
      surface: routeSurface(3, { modal: ["installer", "success"] }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, modalButton(label), callback,
      ),
    })),
    {
      callback: "set_gpu_mode",
      surface: routeSurface(5),
      run: async ({ bidi, context, scope }) => routeSelect(
        bidi, context, scope, combobox("GPU mode"), { label: "iGPU only" }, "set_gpu_mode",
      ),
    },
    {
      callback: "enable_discrete_graphics",
      surface: routeSurface(5, { graphicsRecovery: true }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Enable discrete graphics"), "enable_discrete_graphics",
      ),
    },
    {
      callback: "set_nvidia_loaded",
      surface: routeSurface(5, { coverageFixture: "graphics-actions" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Load NVIDIA kernel modules"), "set_nvidia_loaded",
      ),
    },
    {
      callback: "set_nvidia_boot_blacklisted",
      surface: routeSurface(5),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, switchControl("Future boots"), "set_nvidia_boot_blacklisted",
      ),
    },
    {
      callback: "set_nvidia_framebuffer_boot_vga_only",
      surface: routeSurface(5),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, switchControl("Framebuffer only on boot_vga"),
        "set_nvidia_framebuffer_boot_vga_only",
      ),
    },
    {
      callback: "deactivate_dgpu",
      surface: routeSurface(5, { coverageFixture: "graphics-actions" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Deactivate discrete GPU"), "deactivate_dgpu",
      ),
    },
    {
      callback: "reboot_system",
      surface: routeSurface(5, { coverageFixture: "graphics-actions" }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, button("Restart now"), "reboot_system",
      ),
    },
    {
      callback: "open_dgpu_consumers_dialog",
      surface: routeSurface(5),
      run: async ({ bidi, context, scope }) => {
        const opened = await routeAction(bidi, context, scope,
          button("View applications"), "open_dgpu_consumers_dialog");
        const dialogControls = await routeInventory(bidi, context, `${scope} dialog`,
          "controls.some((control) => control.role === 'groupbox'"
            + " && control.accessible_id === 'dgpu-consumers-dialog')",
          semanticTreeFingerprint(opened.controls));
        invariant(dialogControls.some((control) => control.role === "groupbox"
            && control.accessible_id === "dgpu-consumers-dialog"),
        `${scope}: View applications did not expose the production dialog`);
      },
    },
    {
      callback: "refresh_dgpu_consumers_dialog",
      surface: routeSurface(5, { dgpu: { variant: "populated", tab: 0, mode: 0 } }),
      run: async ({ bidi, context, scope }) => routeAction(
        bidi, context, scope, modalButton("Refresh"), "refresh_dgpu_consumers_dialog",
      ),
    },
    {
      callback: "copy_dgpu_consumer_command",
      surface: routeSurface(5, { dgpu: { variant: "populated", tab: 0, mode: 0 } }),
      run: async ({ bidi, context, scope }) => {
        const details = await routeAction(bidi, context, `${scope} details`, {
          role: "button", accessibleId: `dgpu-toggle-details-${populatedDgpuKey}`,
        });
        const expanded = await routeInventory(bidi, context, `${scope} expanded details`,
          "controls.some((control) => control.role === 'button'"
            + ` && control.accessible_id === ${JSON.stringify(`dgpu-toggle-details-${populatedDgpuKey}`)}`
            + " && control.enabled === true)",
          semanticTreeFingerprint(details.controls));
        invariant(expanded.some((control) => routeControlMatches(control, {
          role: "button", accessibleId: `dgpu-copy-command-${populatedDgpuKey}`,
        })),
          `${scope}: expanded details did not expose Copy full command above the scroll fold`);
        await routeAction(bidi, context, scope, {
          role: "button", accessibleId: `dgpu-copy-command-${populatedDgpuKey}`,
        },
          "copy_dgpu_consumer_command");
      },
    },
    {
      callback: "confirm_close_dgpu_consumer",
      surface: routeSurface(5, { dgpu: { variant: "populated", tab: 0, mode: 0 } }),
      run: async ({ bidi, context, scope }) => {
        const requested = await routeAction(bidi, context, `${scope} request close`,
          { role: "button", accessibleId: `dgpu-request-close-${populatedDgpuKey}` });
        await waitForRouteControl(bidi, context, `${scope} confirmation`,
          { role: "button", accessibleId: `dgpu-confirm-close-${populatedDgpuKey}` },
          semanticTreeFingerprint(requested.controls));
        await routeAction(bidi, context, scope,
          { role: "button", accessibleId: `dgpu-confirm-close-${populatedDgpuKey}` },
          "confirm_close_dgpu_consumer");
      },
    },
    {
      callback: "confirm_close_all_dgpu_consumers",
      surface: routeSurface(5),
      run: async ({ bidi, context, scope }) => {
        const opened = await routeAction(bidi, context, `${scope} request all`,
          button("Force close applications"));
        await waitForRouteControl(bidi, context, `${scope} confirmation`,
          button("Send close requests"), semanticTreeFingerprint(opened.controls));
        await routeAction(bidi, context, scope, button("Send close requests"),
          "confirm_close_all_dgpu_consumers");
      },
    },
  ];
}

async function runDirectCallbackAcceptance(bidi, context, directCallbacks, callbackName = null) {
  // This is a legitimate large desktop surface, not a coordinate scroll
  // workaround: it exposes every real control in long dashboard/settings
  // documents to the production accessibility tree. The separate matrices
  // below still prove the constrained ScrollView layouts.
  await setLogicalViewport(bidi, context, 1180, 2400, 1);
  const viewport = await waitForAuditState(bidi, context,
    viewportPredicate(1180, 2400, 1), bidi.timeoutMs);
  invariant(!viewport.timeout, "direct callback acceptance viewport did not settle");
  const allCases = directCallbackCases();
  const declared = new Set(allCases.map((testCase) => testCase.callback));
  invariant(declared.size === allCases.length,
    "direct callback acceptance declares a callback more than once");
  const absent = [...directCallbacks].filter((callback) => !declared.has(callback)).sort();
  const extra = [...declared].filter((callback) => !directCallbacks.has(callback)).sort();
  invariant(absent.length === 0 && extra.length === 0,
    `direct callback case contract drift: absent=${absent.join(", ") || "none"}; extra=${extra.join(", ") || "none"}`);
  const cases = callbackName === null
    ? allCases
    : allCases.filter((testCase) => testCase.callback === callbackName);
  invariant(callbackName === null || cases.length === 1,
    `no direct callback journey is declared for ${JSON.stringify(callbackName)}`);
  let actions = 0;
  for (const [index, testCase] of cases.entries()) {
    console.log(`Direct callback ${index + 1}/${cases.length}: ${testCase.callback}`);
    await routeCase(bidi, context, testCase);
    actions += 1;
  }
  await resetScenarioFixtures(bidi, context);
  return { cases: cases.length, actions };
}

function assertNoCallback(result, scope) {
  const before = result?.callback_trace?.before;
  const after = result?.callback_trace?.after;
  invariant(before && after
      && before.callback_count === after.callback_count
      && before.last_callback === after.last_callback,
  `${scope}: local UI action unexpectedly emitted a backend callback: ${JSON.stringify(result?.callback_trace)}`);
}

async function waitForNoActiveOverlay(bidi, context, scope, prior = null) {
  const snapshot = await waitForAuditState(bidi, context,
    `!controls.some((control) => control.role === "groupbox"
      && (control.accessible_id === "dialog-shell"
        || control.accessible_id === "dgpu-consumers-dialog"))`,
    bidi.timeoutMs,
    prior,
  );
  invariant(!snapshot.timeout, `${scope}: overlay did not close`);
  return snapshot;
}

async function runModalLocalActionAcceptance(bidi, context) {
  // Each entry starts from a fresh fixture. This covers every visible modal
  // button, including local-only Cancel/Discard paths that have no daemon
  // callback and therefore are intentionally outside the 71-callback map.
  const cases = [
    ...[
      ["conflict-skip", "conflict_skip"],
      ["conflict-rename", "conflict_rename"],
      ["conflict-overwrite", "conflict_overwrite"],
    ].map(([id, callback]) => ({ kind: "conflict", variant: "default", page: 1, id, callback, closes: true })),
    ...[
      ["clamp-cancel", "clamp_cancel"],
      ["clamp-apply-only", "clamp_apply"],
      ["clamp-apply-save", "clamp_apply_save"],
    ].map(([id, callback]) => ({ kind: "clamp", variant: "default", page: 1, id, callback, closes: true })),
    { kind: "preset_leave", variant: "both", page: 1, id: "preset-leave-cancel", noCallback: true, closes: true },
    { kind: "preset_leave", variant: "both", page: 1, id: "preset-leave-discard", closes: true },
    // The same primary control owns three distinct domain routes. Cover the
    // save-only and apply-only conditions here as real modal interactions,
    // not only through the optional route-discovery diagnostic.
    { kind: "preset_leave", variant: "save", page: 1, id: "preset-leave-resolve", callback: "save_preset", staysOpen: true },
    { kind: "preset_leave", variant: "apply", page: 1, id: "preset-leave-resolve", callback: "apply_preset", closes: true },
    // The preview deliberately does not pretend that a hardware apply/save
    // completed, so the real resolve route remains open until its daemon
    // completion state arrives.
    { kind: "preset_leave", variant: "both", page: 1, id: "preset-leave-resolve", callback: "apply_save_preset", staysOpen: true },
    { kind: "update", variant: "default", page: 3, id: "update-later", callback: "install_update_later", closes: true },
    { kind: "update", variant: "default", page: 3, id: "update-apply", callback: "install_update_now", closes: true },
    { kind: "installer", variant: "running", page: 3, id: "installer-copy-log", callback: "installer_copy_log", staysOpen: true },
    { kind: "installer", variant: "success", page: 3, id: "installer-copy-log", callback: "installer_copy_log", staysOpen: true },
    { kind: "installer", variant: "success", page: 3, id: "installer-close", callback: "installer_close", closes: true },
    { kind: "installer", variant: "success", page: 3, id: "installer-restart-now", callback: "installer_restart_now", staysOpen: true },
    { kind: "installer", variant: "warning", page: 3, id: "installer-copy-log", callback: "installer_copy_log", staysOpen: true },
    { kind: "installer", variant: "warning", page: 3, id: "installer-close", callback: "installer_close", closes: true },
    { kind: "installer", variant: "warning", page: 3, id: "installer-restart-now", callback: "installer_restart_now", staysOpen: true },
    { kind: "installer", variant: "warning-reboot", page: 3, id: "installer-copy-log", callback: "installer_copy_log", staysOpen: true },
    { kind: "installer", variant: "warning-reboot", page: 3, id: "installer-close", callback: "installer_close", closes: true },
    { kind: "installer", variant: "failure", page: 3, id: "installer-copy-log", callback: "installer_copy_log", staysOpen: true },
    { kind: "installer", variant: "failure", page: 3, id: "installer-close", callback: "installer_close", closes: true },
    { kind: "installer", variant: "reboot", page: 3, id: "installer-copy-log", callback: "installer_copy_log", staysOpen: true },
    { kind: "installer", variant: "reboot", page: 3, id: "installer-close", callback: "installer_close", closes: true },
    { kind: "installer", variant: "reboot", page: 3, id: "installer-restart-now", callback: "installer_restart_now", staysOpen: true },
  ];
  let actions = 0;
  for (const testCase of cases) {
    const scope = `local modal ${testCase.kind}:${testCase.variant}:${testCase.id}`;
    await prepareControlSurface(bidi, context, {
      name: scope,
      page: testCase.page,
      languageIndex: 1,
      fontIndex: 1,
      modal: [testCase.kind, testCase.variant],
    });
    const activated = await routeAction(bidi, context, scope,
      { role: "button", accessibleId: testCase.id }, testCase.callback ?? null);
    if (testCase.noCallback) assertNoCallback(activated.result, scope);
    if (testCase.closes) {
      await waitForNoActiveOverlay(bidi, context, scope,
        semanticTreeFingerprint(activated.controls));
    }
    if (testCase.staysOpen) {
      // A modeled external action (apply/save/restart/copy) can leave both
      // the dialog and its semantic tree intentionally unchanged while the
      // daemon owns completion. Assert it remains reachable; do not demand a
      // synthetic tree transition that production correctly does not make.
      await waitForOverlaySemanticTree(bidi, context, scope, testCase.kind);
    }
    actions += 1;
  }

  // A busy preset-leave operation shows the same three semantic actions but
  // must make every one inert. Exercise the normal disabled bridge here;
  // forced-disabled mutation resistance has its own dedicated regression.
  const busyScope = "local modal preset_leave:busy";
  await prepareControlSurface(bidi, context, {
    name: busyScope,
    page: 1,
    languageIndex: 1,
    fontIndex: 1,
    modal: ["preset_leave", "busy"],
  });
  const busyControls = assertControlInventory(await controlInventory(bidi, context), busyScope);
  const busyActions = busyControls.filter((control) => [
    "preset-leave-cancel", "preset-leave-discard", "preset-leave-resolve",
  ].includes(control.accessible_id));
  invariant(busyActions.length === 3 && busyActions.every((control) => control.enabled === false),
    `${busyScope}: a busy action remained enabled: ${JSON.stringify(busyActions)}`);
  const rejected = await rawControlAction(bidi, context, busyActions[0]);
  invariant(rejected?.ok === false && rejected.error === "control is disabled",
    `${busyScope}: normal disabled action was not rejected: ${JSON.stringify(rejected)}`);
  await resetScenarioFixtures(bidi, context);
  // The bridge rejects a disabled action before it reaches ElementHandle, so
  // this validates the disabled gate but is not a real user action.
  return actions;
}

function installerJournalSlider(controls, scope) {
  const sliders = enabledControls(controls, "slider", "decrement")
    .filter((control) => control.actions?.increment === true && control.actions?.set_value === true);
  invariant(sliders.length === 1,
    `${scope}: expected one enabled installer journal slider, found ${sliders.length}: ${JSON.stringify(sliders)}`);
  return sliders[0];
}

async function runInstallerJournalAccessibilityAcceptance(bidi, context) {
  const scope = "installer journal accessibility";
  const scenario = { width: 780, height: 600, dpr: 1, languageIndex: 0, fontIndex: 4 };
  await setLogicalViewport(bidi, context, scenario.width, scenario.height, scenario.dpr);
  const viewport = await waitForAuditState(bidi, context,
    viewportPredicate(scenario.width, scenario.height, scenario.dpr), bidi.timeoutMs);
  invariant(!viewport.timeout, `${scope}: constrained viewport did not settle`);
  await prepareControlSurface(bidi, context, {
    name: scope,
    page: 3,
    languageIndex: scenario.languageIndex,
    fontIndex: scenario.fontIndex,
    modal: ["installer", "running"],
  });
  let snapshot = await waitForAuditState(bidi, context,
    "state.installer_log?.bottom_y < -0.5 && state.installer_log?.following === true",
    bidi.timeoutMs,
  );
  invariant(!snapshot.timeout,
    `${scope}: fixture did not expose an overflowing, bottom-following journal: ${JSON.stringify(snapshot)}`);
  let slider = installerJournalSlider(assertControlInventory(snapshot.inventory, scope), scope);
  const initialY = snapshot.state.installer_log.viewport_y;

  const decremented = await activateControl(bidi, context, slider, "decrement");
  assertNoCallback(decremented, `${scope}: decrement`);
  snapshot = await waitForAuditState(bidi, context,
    `state.installer_log?.viewport_y > ${initialY + 0.5}
      && state.installer_log?.following === false`,
    bidi.timeoutMs,
    snapshot.semantic_tree_fingerprint,
  );
  invariant(!snapshot.timeout,
    `${scope}: decrement did not leave bottom-follow and move the journal upward: ${JSON.stringify(snapshot)}`);
  const afterDecrementY = snapshot.state.installer_log.viewport_y;

  slider = installerJournalSlider(assertControlInventory(snapshot.inventory, `${scope} after decrement`), scope);
  const incremented = await activateControl(bidi, context, slider, "increment");
  assertNoCallback(incremented, `${scope}: increment`);
  snapshot = await waitForAuditState(bidi, context,
    `state.installer_log?.viewport_y < ${afterDecrementY - 0.5}`,
    bidi.timeoutMs,
    snapshot.semantic_tree_fingerprint,
  );
  invariant(!snapshot.timeout,
    `${scope}: increment did not move the journal toward the latest line: ${JSON.stringify(snapshot)}`);

  slider = installerJournalSlider(assertControlInventory(snapshot.inventory, `${scope} after increment`), scope);
  const setTop = await activateControl(bidi, context, slider, "set_value", "0");
  assertNoCallback(setTop, `${scope}: set top`);
  ACTUAL_CONTROL_KINDS.add(`${slider.role}:set_value`);
  snapshot = await waitForAuditState(bidi, context,
    "state.installer_log?.viewport_y >= -0.5 && state.installer_log?.following === false",
    bidi.timeoutMs,
    snapshot.semantic_tree_fingerprint,
  );
  invariant(!snapshot.timeout,
    `${scope}: set-value 0 did not reach the journal top: ${JSON.stringify(snapshot)}`);

  slider = installerJournalSlider(assertControlInventory(snapshot.inventory, `${scope} after set top`), scope);
  const maxOffset = Math.ceil(-snapshot.state.installer_log.bottom_y);
  invariant(maxOffset > 0, `${scope}: journal lost its scroll range before set-value max`);
  const setBottom = await activateControl(bidi, context, slider, "set_value", String(maxOffset));
  assertNoCallback(setBottom, `${scope}: set bottom`);
  snapshot = await waitForAuditState(bidi, context,
    `state.installer_log?.viewport_y <= state.installer_log?.bottom_y + 0.5
      && state.installer_log?.following === true`,
    bidi.timeoutMs,
    snapshot.semantic_tree_fingerprint,
  );
  invariant(!snapshot.timeout,
    `${scope}: set-value max did not restore journal bottom-follow: ${JSON.stringify(snapshot)}`);
  return 4;
}

async function runInstallerWarningRebootAcceptance(bidi, context) {
  // Installer warnings and a required system reboot are independent backend
  // facts. The combined state must keep the warning verdict while switching
  // its terminal affordances from Legionix restart to full system reboot.
  const scope = "installer warning plus reboot";
  await prepareControlSurface(bidi, context, {
    name: scope, page: 3, languageIndex: 1, fontIndex: 1,
  });
  const baseline = assertControlInventory(await controlInventory(bidi, context), scope);
  const setup = await auditAction(bidi, context, "set_modal_fixture", {
    text: "installer", secondaryText: "warning-reboot",
  });
  invariant(setup?.ok === true
      && setup.state?.dialogs?.installer === true
      && setup.state?.dialogs?.installer_finished === true
      && setup.state?.dialogs?.installer_ok === true
      && setup.state?.dialogs?.installer_warning === true
      && setup.state?.dialogs?.installer_reboot_required === true
      && setup.state?.dialogs?.installer_label === "Installation completed with a deterministic warning: the optional tray integration needs manual review.",
  `${scope}: combined installer fixture did not preserve warning/reboot facts: ${JSON.stringify(setup)}`);
  const controls = await waitForOverlaySemanticTree(bidi, context, scope, "installer", bidi.timeoutMs,
    semanticTreeFingerprint(baseline));
  const copy = controls.find((control) => control.role === "button"
    && control.accessible_id === "installer-copy-log");
  const later = controls.find((control) => control.role === "button"
    && control.accessible_id === "installer-close");
  const reboot = controls.find((control) => control.role === "button"
    && control.accessible_id === "installer-restart-now");
  invariant(copy?.enabled === true && copy.label === "Copy log"
      && later?.enabled === true && later.label === "Reboot later"
      && reboot?.enabled === true && reboot.label === "Reboot system now",
  `${scope}: terminal action labels did not follow combined warning/reboot state: ${JSON.stringify({ copy, later, reboot })}`);
  invariant(!controls.some((control) => control.role === "button"
      && ["Restart Legionix now", "Restart later"].includes(control.label)),
  `${scope}: application-restart action leaked into system-reboot state`);
  const activated = await routeAction(bidi, context, scope,
    { role: "button", accessibleId: "installer-restart-now" }, "installer_restart_now");
  const retained = await waitForOverlaySemanticTree(bidi, context, `${scope} external intent retained`,
    "installer", bidi.timeoutMs);
  invariant(retained.some((control) => control.accessible_id === "installer-restart-now"),
    `${scope}: preview invented an external reboot success and dismissed the terminal dialog: ${JSON.stringify({ activated, retained })}`);
  return 1;
}

async function runLocalControlJourneyAcceptance(bidi, context) {
  const width = 1180;
  const height = 2400;
  const dpr = 1;
  await setLogicalViewport(bidi, context, width, height, dpr);
  const viewport = await waitForAuditState(bidi, context,
    viewportPredicate(width, height, dpr), bidi.timeoutMs);
  invariant(!viewport.timeout, "local-control acceptance viewport did not settle");
  let actions = 0;

  // Dashboard quick links are separate local navigation routes, not rail
  // items. Prove both finish on their intended pages.
  for (const [id, page, pageName] of [
    ["dashboard-open-performance", 1, "performance"],
    ["dashboard-open-graphics", 5, "graphics"],
  ]) {
    const scope = `dashboard quick link ${id}`;
    await prepareControlSurface(bidi, context, {
      name: scope, page: 0, languageIndex: 1, fontIndex: 1,
    });
    const opened = await routeAction(bidi, context, scope, { role: "button", accessibleId: id });
    invariant(opened.result.after?.page === page,
      `${scope}: did not route to ${pageName}: ${JSON.stringify(opened.result.after)}`);
    await routeInventory(bidi, context, scope,
      `state.page === ${page} && state.page_name === ${JSON.stringify(pageName)}`,
      semanticTreeFingerprint(opened.controls));
    actions += 1;
  }

  // These shared controls are rendered once more in Dashboard than on their
  // dedicated pages. Exercise the Dashboard instances themselves: a shared
  // callback route on Graphics/Battery is not evidence that this layout's
  // conditional replacement or selector wiring is reachable.
  const dashboardProfileScope = "dashboard profile selector";
  await prepareControlSurface(bidi, context, {
    name: dashboardProfileScope, page: 0, languageIndex: 1, fontIndex: 1,
  });
  await routeSelect(bidi, context, dashboardProfileScope,
    { role: "combobox", accessibleId: "dashboard-profile-selector" },
    { selected: false }, "set_profile");
  actions += 1;

  const dashboardGpuSelectorScope = "dashboard GPU mode selector";
  await prepareControlSurface(bidi, context, {
    name: dashboardGpuSelectorScope, page: 0, languageIndex: 1, fontIndex: 1,
  });
  await routeSelect(bidi, context, dashboardGpuSelectorScope,
    { role: "combobox", label: "GPU mode" },
    { selected: false }, "set_gpu_mode");
  actions += 1;

  const batteryRapidChargeScope = "battery rapid charge selector";
  await prepareControlSurface(bidi, context, {
    name: batteryRapidChargeScope, page: 2, languageIndex: 1, fontIndex: 1,
  });
  await routeAction(bidi, context, batteryRapidChargeScope,
    { role: "switch", label: "Rapid Charge", checked: true }, "set_rapid_charge");
  actions += 1;

  const dashboardRecoveryScope = "dashboard enable discrete graphics";
  await prepareControlSurface(bidi, context, {
    name: dashboardRecoveryScope, page: 0, languageIndex: 1, fontIndex: 1,
    graphicsRecovery: true,
  });
  const recovery = await routeAction(bidi, context, dashboardRecoveryScope,
    { role: "button", label: "Enable discrete graphics" }, "enable_discrete_graphics");
  invariant(!recovery.controls.some((control) => control.role === "combobox"
      && control.label === "GPU mode"),
  `${dashboardRecoveryScope}: recovery button did not replace the normal GPU-mode selector`);
  actions += 1;

  const dashboardRebootScope = "dashboard GPU mode reboot";
  await prepareControlSurface(bidi, context, {
    name: dashboardRebootScope, page: 0, languageIndex: 1, fontIndex: 1,
    coverageFixture: "dashboard-graphics-reboot",
  });
  await routeAction(bidi, context, dashboardRebootScope,
    { role: "button", label: "Restart now" }, "reboot_system");
  actions += 1;

  // Header update affordance opens the same dialog as startup detection; it
  // needs an actual click in addition to the dialog fixture paths.
  const updateScope = "header update affordance";
  await prepareControlSurface(bidi, context, {
    name: updateScope, page: 3, languageIndex: 1, fontIndex: 1,
    coverageFixture: "settings-actions",
  });
  const updateOpened = await routeAction(bidi, context, updateScope,
    { role: "button", accessibleId: "header-update-available" });
  await waitForOverlaySemanticTree(bidi, context, updateScope, "update", bidi.timeoutMs,
    semanticTreeFingerprint(updateOpened.controls));
  actions += 1;

  // Settings tabs are local controlled state. Traverse there and back via
  // actual tabs instead of using the fixture-only tab setter.
  const tabsScope = "settings local tabs";
  await prepareControlSurface(bidi, context, {
    name: tabsScope, page: 3, languageIndex: 1, fontIndex: 1,
  });
  const appearance = await routeAction(bidi, context, `${tabsScope} appearance`,
    { role: "tab", label: "Appearance" });
  await routeInventory(bidi, context, `${tabsScope} appearance settled`,
    "state.settings?.active_tab === 1", semanticTreeFingerprint(appearance.controls));
  const general = await routeAction(bidi, context, `${tabsScope} general`,
    { role: "tab", label: "General" });
  await routeInventory(bidi, context, `${tabsScope} general settled`,
    "state.settings?.active_tab === 0", semanticTreeFingerprint(general.controls));
  actions += 2;

  // Regression for controlled selectors in the app-rule form: both choices
  // must survive until Add rather than falling back to index zero.
  const ruleScope = "settings app-rule controlled selectors";
  await prepareControlSurface(bidi, context, {
    name: ruleScope, page: 3, languageIndex: 1, fontIndex: 1,
  });
  const profile = await routeSelect(bidi, context, `${ruleScope} profile`,
    { role: "combobox", accessibleId: "new-rule-profile-selector" }, { label: "Custom" });
  await waitForRouteControl(bidi, context, `${ruleScope} preset visible`,
    { role: "combobox", accessibleId: "new-rule-preset-selector", action: "expand" },
    semanticTreeFingerprint(profile.controls));
  await routeSelect(bidi, context, `${ruleScope} preset`,
    { role: "combobox", accessibleId: "new-rule-preset-selector" }, { selected: false });
  await routeText(bidi, context, `${ruleScope} pattern`,
    { role: "text-input", accessibleId: "app-rule-pattern-input" }, "browser-controlled-rule");
  const ruleAdded = await routeAction(bidi, context, `${ruleScope} add`,
    { role: "button", accessibleId: "app-rule-add" }, "add_app_rule");
  invariant(/browser-controlled-rule \| [1-9]\d* \| [1-9]\d*$/.test(
    ruleAdded.result.callback_trace?.after?.last_args ?? ""),
  `${ruleScope}: Add discarded selected profile/preset: ${JSON.stringify(ruleAdded.result.callback_trace?.after)}`);
  actions += 3;

  // The rules model is dynamic. Remove every initially rendered row from a
  // fresh production surface so stale repeater indices cannot let only the
  // first button stand in for all of its siblings.
  const appRuleRowsScope = "settings dynamic app-rule removals";
  await prepareControlSurface(bidi, context, {
    name: appRuleRowsScope, page: 3, languageIndex: 1, fontIndex: 1,
  });
  const appRuleRemoveIds = assertControlInventory(
    await controlInventory(bidi, context), appRuleRowsScope,
  ).filter((control) => control.role === "button"
      && control.enabled === true
      && control.actions?.default === true
      && control.accessible_id.startsWith("app-rule-remove-"))
    .map((control) => control.accessible_id);
  invariant(appRuleRemoveIds.length >= 2,
    `${appRuleRowsScope}: expected every seeded rule to expose a distinct removal action: ${JSON.stringify(appRuleRemoveIds)}`);
  for (const id of appRuleRemoveIds) {
    await prepareControlSurface(bidi, context, {
      name: `${appRuleRowsScope} ${id}`, page: 3, languageIndex: 1, fontIndex: 1,
    });
    await routeAction(bidi, context, `${appRuleRowsScope} ${id}`,
      { role: "button", accessibleId: id }, "remove_app_rule");
    actions += 1;
  }

  // Every visible System row has its own copy affordance. Dynamic models are
  // enumerated from the real semantic tree, not assumed to have one row.
  const systemScope = "system inventory rows";
  await prepareControlSurface(bidi, context, {
    name: systemScope, page: 4, languageIndex: 1, fontIndex: 1,
  });
  const systemState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const rowDescriptors = assertControlInventory(await controlInventory(bidi, context), systemScope)
    .filter((control) => control.role === "button"
      && control.accessible_id.startsWith("system-info-row-")
      && control.enabled === true && control.actions?.default === true)
    .map((control) => ({ id: control.accessible_id, label: control.label }));
  invariant(rowDescriptors.length === systemState.system?.info_row_count,
    `${systemScope}: semantic rows ${rowDescriptors.length} disagree with model ${systemState.system?.info_row_count}`);
  for (const row of rowDescriptors) {
    const copied = await routeAction(bidi, context, `${systemScope} ${row.id}`,
      { role: "button", accessibleId: row.id }, "copy_sysinfo_row");
    const key = row.label.split(":")[0];
    invariant((copied.result.callback_trace?.after?.last_args ?? "").startsWith(key),
      `${systemScope}: copy callback did not retain row key ${JSON.stringify(row.label)}`);
    actions += 1;
  }
  await routeAction(bidi, context, `${systemScope} all`,
    { role: "button", accessibleId: "system-copy-all" }, "copy_sysinfo_all");
  actions += 1;

  // Each editable Performance slider must be reachable. A fresh page per
  // item avoids dirty state hiding a later control and works for dynamic
  // CPU/GPU/firmware/fan models alike.
  const sliderScope = "performance dynamic sliders";
  await prepareControlSurface(bidi, context, {
    name: sliderScope, page: 1, languageIndex: 1, fontIndex: 1,
  });
  const sliderDescriptors = assertControlInventory(await controlInventory(bidi, context), sliderScope)
    .filter((control) => control.role === "slider" && control.enabled === true
      && control.actions?.increment === true)
    .map((control) => ({ identity: control.identity, label: control.label }));
  invariant(sliderDescriptors.length > 0, `${sliderScope}: no editable sliders were exposed`);
  for (const slider of sliderDescriptors) {
    await prepareControlSurface(bidi, context, {
      name: `${sliderScope} ${slider.label}`, page: 1, languageIndex: 1, fontIndex: 1,
    });
    const controls = assertControlInventory(await controlInventory(bidi, context), `${sliderScope} ${slider.label}`);
    const current = controls.find((control) => control.identity === slider.identity);
    invariant(current?.enabled === true && current.actions?.increment === true,
      `${sliderScope}: slider disappeared or became inert: ${slider.label}`);
    let edited = await activateControl(bidi, context, current, "increment");
    let changed = callbackAdvanced(edited, [
      "attr_edited", "firmware_profile_attr_edited", "edit_fan_curve_point",
    ]) || edited.state_changed === true;
    // A slider at its upper bound correctly ignores Increment. That is not a
    // reachability failure: prove the same real control can move inward with
    // Decrement before declaring the dynamic row broken.
    if (!changed && current.actions?.decrement === true) {
      const afterIncrement = assertControlInventory(
        await controlInventory(bidi, context), `${sliderScope} ${slider.label} upper bound`,
      ).find((control) => control.identity === slider.identity);
      invariant(afterIncrement?.enabled === true && afterIncrement.actions?.decrement === true,
        `${sliderScope}: upper-bound slider lost its decrement action: ${slider.label}`);
      edited = await activateControl(bidi, context, afterIncrement, "decrement");
      changed = callbackAdvanced(edited, [
        "attr_edited", "firmware_profile_attr_edited", "edit_fan_curve_point",
      ]) || edited.state_changed === true;
    }
    invariant(changed, `${sliderScope}: neither direction updated ${slider.label}`);
    actions += 1;
  }

  const dgpuKey = "preview-browser-18421-933281";
  const prepareDgpu = async (scope, tab = 0, variant = "populated") => prepareControlSurface(bidi, context, {
    name: scope, page: 5, languageIndex: 1, fontIndex: 1,
    dgpu: { variant, tab, mode: 0 },
  });
  const dgpuState = () => evaluateJson(bidi, context, "window.legionixAudit.state()");

  await prepareDgpu("dGPU local close");
  const closed = await routeAction(bidi, context, "dGPU local close",
    { role: "button", accessibleId: "dgpu-close" });
  assertNoCallback(closed.result, "dGPU local close");
  await waitForNoActiveOverlay(bidi, context, "dGPU local close", semanticTreeFingerprint(closed.controls));
  actions += 1;

  await prepareDgpu("dGPU local details");
  const detailed = await routeAction(bidi, context, "dGPU local details open",
    { role: "button", accessibleId: `dgpu-toggle-details-${dgpuKey}` });
  assertNoCallback(detailed.result, "dGPU local details open");
  const detailsState = await waitForAuditState(bidi, context,
    "state.dgpu_dialog?.command_expanded === true", bidi.timeoutMs,
    semanticTreeFingerprint(detailed.controls));
  invariant(!detailsState.timeout, "dGPU local details did not expand");
  const collapsed = await routeAction(bidi, context, "dGPU local details close",
    { role: "button", accessibleId: `dgpu-toggle-details-${dgpuKey}` });
  assertNoCallback(collapsed.result, "dGPU local details close");
  const collapsedState = await waitForAuditState(bidi, context,
    "state.dgpu_dialog?.command_expanded === false", bidi.timeoutMs,
    semanticTreeFingerprint(collapsed.controls));
  invariant(!collapsedState.timeout, "dGPU local details did not collapse");
  actions += 2;

  await prepareDgpu("dGPU local row cancel");
  const requested = await routeAction(bidi, context, "dGPU local row close request",
    { role: "button", accessibleId: `dgpu-request-close-${dgpuKey}` });
  assertNoCallback(requested.result, "dGPU local row close request");
  await waitForRouteControl(bidi, context, "dGPU local row cancel visible",
    { role: "button", accessibleId: `dgpu-cancel-close-${dgpuKey}` },
    semanticTreeFingerprint(requested.controls));
  const rowCancelled = await routeAction(bidi, context, "dGPU local row cancel",
    { role: "button", accessibleId: `dgpu-cancel-close-${dgpuKey}` });
  assertNoCallback(rowCancelled.result, "dGPU local row cancel");
  const rowCancelState = await dgpuState();
  invariant(rowCancelState.dgpu_dialog?.visible === true
      && rowCancelState.dgpu_dialog?.pending_close === false,
  `dGPU local row cancel left a pending destructive action: ${JSON.stringify(rowCancelState.dgpu_dialog)}`);
  actions += 2;

  await prepareDgpu("dGPU local tabs");
  const systemTab = await routeAction(bidi, context, "dGPU local system tab",
    { role: "tab", selected: false });
  const systemTabState = await dgpuState();
  invariant(systemTabState.dgpu_dialog?.active_tab === 1,
    `dGPU local system tab did not select system holders: ${JSON.stringify(systemTabState.dgpu_dialog)}`);
  const userTab = await routeAction(bidi, context, "dGPU local applications tab",
    { role: "tab", selected: false });
  const userTabState = await dgpuState();
  invariant(userTabState.dgpu_dialog?.active_tab === 0,
    `dGPU local applications tab did not restore applications: ${JSON.stringify(userTabState.dgpu_dialog)}`);
  void systemTab;
  void userTab;
  actions += 2;

  // A protected application and every protected system holder may disclose
  // diagnostics, but must never grow a close/copy route. Enumerate model
  // siblings rather than treating the first row as their proxy.
  const protectedUserScope = "dGPU protected application details";
  await prepareDgpu(protectedUserScope);
  const protectedUserDetails = await routeAction(bidi, context, `${protectedUserScope} open`,
    { role: "button", accessibleId: "dgpu-toggle-details-preview-protected-24003-1182003" });
  const protectedUserControls = await routeInventory(bidi, context, `${protectedUserScope} inventory`,
    "state.dgpu_dialog?.command_expanded === true", semanticTreeFingerprint(protectedUserDetails.controls));
  invariant(!protectedUserControls.some((control) => control.accessible_id.startsWith("dgpu-request-close-preview-protected-"))
      && !protectedUserControls.some((control) => control.accessible_id.startsWith("dgpu-copy-command-preview-protected-")),
  `${protectedUserScope}: protected application exposed an unsafe close/copy action`);
  await routeAction(bidi, context, `${protectedUserScope} close`,
    { role: "button", accessibleId: "dgpu-toggle-details-preview-protected-24003-1182003" });
  actions += 2;

  const protectedSystemScope = "dGPU protected system details";
  await prepareDgpu(protectedSystemScope, 1);
  const protectedSystemIds = assertControlInventory(
    await controlInventory(bidi, context), protectedSystemScope,
  ).filter((control) => control.role === "button"
      && control.enabled === true
      && control.actions?.default === true
      && control.accessible_id.startsWith("dgpu-toggle-details-system-"))
    .map((control) => control.accessible_id);
  invariant(protectedSystemIds.length >= 2,
    `${protectedSystemScope}: fixture did not expose every protected system holder: ${JSON.stringify(protectedSystemIds)}`);
  for (const id of protectedSystemIds) {
    await prepareDgpu(`${protectedSystemScope} ${id}`, 1);
    const opened = await routeAction(bidi, context, `${protectedSystemScope} ${id} open`,
      { role: "button", accessibleId: id });
    const controls = await routeInventory(bidi, context, `${protectedSystemScope} ${id} inventory`,
      "state.dgpu_dialog?.command_expanded === true", semanticTreeFingerprint(opened.controls));
    invariant(!controls.some((control) => control.accessible_id.startsWith("dgpu-request-close-system-"))
        && !controls.some((control) => control.accessible_id.startsWith("dgpu-copy-command-system-")),
    `${protectedSystemScope}: ${id} exposed an unsafe close/copy action`);
    await routeAction(bidi, context, `${protectedSystemScope} ${id} close`,
      { role: "button", accessibleId: id });
    actions += 2;
  }

  // The page-level force-close control transitions into a confirmation. Test
  // the user's safe escape route through the real button, not fixture state.
  const allScope = "dGPU local close-all cancel";
  await prepareControlSurface(bidi, context, {
    name: allScope, page: 5, languageIndex: 1, fontIndex: 1,
  });
  const allRequested = await routeAction(bidi, context, allScope,
    { role: "button", accessibleId: "dgpu-force-close-applications" }, "open_dgpu_consumers_dialog");
  await waitForRouteControl(bidi, context, `${allScope} confirmation`,
    { role: "button", accessibleId: "dgpu-cancel-close-all" },
    semanticTreeFingerprint(allRequested.controls));
  const allCancelled = await routeAction(bidi, context, `${allScope} cancel`,
    { role: "button", accessibleId: "dgpu-cancel-close-all" });
  assertNoCallback(allCancelled.result, `${allScope} cancel`);
  const allCancelState = await dgpuState();
  invariant(allCancelState.dgpu_dialog?.visible === true
      && allCancelState.dgpu_dialog?.close_all_confirming === false,
  `${allScope}: cancellation did not return to the non-destructive dialog state`);
  actions += 2;

  await prepareDgpu("dGPU action-running disabled", 0, "action_running");
  const actionRunningControls = assertControlInventory(await controlInventory(bidi, context),
    "dGPU action-running disabled");
  const actionRunningClose = actionRunningControls.find((control) => control.accessible_id === "dgpu-close");
  invariant(actionRunningClose?.enabled === false,
    `dGPU action-running left Close enabled: ${JSON.stringify(actionRunningClose)}`);
  const actionRunningRejected = await rawControlAction(bidi, context, actionRunningClose);
  invariant(actionRunningRejected?.ok === false && actionRunningRejected.error === "control is disabled",
    `dGPU action-running allowed a disabled action: ${JSON.stringify(actionRunningRejected)}`);

  actions += await runInstallerJournalAccessibilityAcceptance(bidi, context);
  actions += await runInstallerWarningRebootAcceptance(bidi, context);
  actions += await runModalLocalActionAcceptance(bidi, context);
  await resetScenarioFixtures(bidi, context);
  return actions;
}

async function waitForPopupRegion(
  bidi, context, scope, accessibleId, prior = null, expectedControlIds = [],
) {
  const controls = await routeInventory(bidi, context, scope,
    `controls.some((control) => control.role === "region"
      && control.accessible_id === ${JSON.stringify(accessibleId)})`,
    prior,
  );
  const region = controls.find((control) => control.role === "region"
    && control.accessible_id === accessibleId);
  invariant(region, `${scope}: opened popup omitted semantic region ${accessibleId}`);
  const state = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  assertViewportContainment(region, state.viewport.width, state.viewport.height,
    `${scope}: popup region`);
  // PopupWindow has a distinct Slint coordinate tree. Its region and the
  // main window can legitimately share local coordinates, so do not infer
  // ownership merely from a rectangle intersection. Each caller supplies
  // stable ids for form actions; radio buttons are exclusive to the palette.
  const popupActions = controls.filter((control) => (expectedControlIds.includes(control.accessible_id)
      || control.role === "radio-button")
    && control.enabled === true && supportedActionCount(control) > 0);
  invariant(popupActions.length > 0,
    `${scope}: popup region has no reachable semantic action`);
  for (const expectedId of expectedControlIds) {
    const control = controls.find((candidate) => candidate.accessible_id === expectedId);
    invariant(control, `${scope}: popup omitted expected control ${expectedId}; semantic controls=`
      + `${controls.map((candidate) => `${candidate.role}:${candidate.accessible_id || candidate.label}`)
        .join(", ")}`);
    invariant(insideFrame(control, region),
      `${scope}: popup control ${expectedId} escapes its region: `
        + JSON.stringify({ control: control.geometry, region: region.geometry }));
  }
  assertActionControlsDoNotOverlap(popupActions, `${scope}: popup actions`);
  return { controls, region, popupActions };
}

async function waitForPopupRegionClosed(bidi, context, scope, accessibleId, prior = null) {
  const snapshot = await waitForAuditState(bidi, context,
    `!controls.some((control) => control.role === "region"
      && control.accessible_id === ${JSON.stringify(accessibleId)})`,
    bidi.timeoutMs,
    prior,
  );
  invariant(!snapshot.timeout, `${scope}: popup region ${accessibleId} did not close`);
  assertControlInventory(snapshot.inventory, `${scope}: closed popup inventory`);
  return snapshot.inventory.controls;
}

async function openPopupRegion(bidi, context, scope, triggerId, regionId, expectedControlIds = []) {
  const opened = await routeAction(bidi, context, `${scope} open`, {
    role: "button", accessibleId: triggerId,
  });
  return waitForPopupRegion(bidi, context, scope, regionId,
    semanticTreeFingerprint(opened.controls), expectedControlIds);
}

async function prepareConstrainedSurface(
  bidi, context, scenario, page, scope, coverageFixture = null,
) {
  await setLogicalViewport(bidi, context, scenario.width, scenario.height, scenario.dpr);
  const viewport = await waitForAuditState(bidi, context,
    viewportPredicate(scenario.width, scenario.height, scenario.dpr), bidi.timeoutMs);
  invariant(!viewport.timeout, `${scope}: viewport did not settle`);
  await prepareControlSurface(bidi, context, {
    name: scope,
    page,
    languageIndex: scenario.languageIndex,
    fontIndex: scenario.fontIndex,
  });
  if (coverageFixture !== null) {
    const setup = await auditAction(bidi, context, "set_coverage_fixture", {
      text: coverageFixture,
    });
    invariant(setup?.ok === true,
      `${scope}: could not prepare constrained ${coverageFixture} fixture: ${JSON.stringify(setup)}`);
    const settled = await waitForAuditState(bidi, context,
      `state.page === ${page}
        && state.pages?.[state.page_name]?.layout_ok === true
        && state.pages?.[state.page_name]?.horizontal_overflow === false`,
      bidi.timeoutMs,
    );
    invariant(!settled.timeout,
      `${scope}: constrained ${coverageFixture} fixture did not settle`);
  }
  const controls = assertControlInventory(await controlInventory(bidi, context),
    `${scope}: base controls`);
  assertHorizontalContainment(controls, scenario.width, `${scope}: base controls`);
  return controls;
}

async function runFullTrayPaletteAcceptance(bidi, context) {
  // The palette is a collection of forty independently focusable radio
  // controls, not one generic selector. Exercise every swatch through its
  // real accessibility action on a surface large enough to make the entire
  // production popup simultaneously reachable; constrained popup placement
  // is covered separately below.
  const scenario = { width: 1920, height: 1080, dpr: 1, languageIndex: 1, fontIndex: 2 };
  const seedScope = "full tray palette inventory";
  await prepareConstrainedSurface(bidi, context, scenario, 1, seedScope);
  const seedPopup = await openPopupRegion(bidi, context, seedScope,
    "preset-tray-color-trigger", "preset-tray-color-region", [
      "preset-tray-color-input", "preset-tray-color-default", "preset-tray-color-apply",
    ]);
  const labels = seedPopup.popupActions
    .filter((control) => control.role === "radio-button" && /^#[0-9A-F]{6}$/i.test(control.label))
    .map((control) => control.label)
    .sort();
  invariant(labels.length === 40 && new Set(labels).size === labels.length,
    `${seedScope}: expected 40 distinct semantic tray-colour swatches, got ${JSON.stringify(labels)}`);
  for (const control of seedPopup.popupActions.filter((candidate) => candidate.role === "radio-button")) {
    invariant(insideFrame(control, seedPopup.region),
      `${seedScope}: palette swatch ${control.label} is not reachable inside the popup frame`);
  }
  const firstLabel = labels[0];
  const firstSwatch = seedPopup.popupActions.find((control) =>
    control.role === "radio-button" && control.label === firstLabel);
  invariant(firstSwatch, `${seedScope}: first palette swatch disappeared before activation`);
  const firstSelected = await activateControl(bidi, context, firstSwatch);
  assertRouteCallback(firstSelected, "set_preset_tray_color", `${seedScope} ${firstLabel}`);
  invariant((firstSelected.callback_trace?.after?.last_args ?? "").endsWith(`| ${firstLabel}`),
    `${seedScope}: initial tray-colour callback did not preserve ${firstLabel}`);
  await waitForPopupRegionClosed(bidi, context, seedScope, "preset-tray-color-region",
    semanticTreeFingerprint(seedPopup.controls));

  let actions = 2;
  for (const label of labels.slice(1)) {
    const scope = `tray palette swatch ${label}`;
    await prepareConstrainedSurface(bidi, context, scenario, 1, scope);
    const popup = await openPopupRegion(bidi, context, scope,
      "preset-tray-color-trigger", "preset-tray-color-region", [
        "preset-tray-color-input", "preset-tray-color-default", "preset-tray-color-apply",
      ]);
    const swatch = popup.popupActions.find((control) =>
      control.role === "radio-button" && control.label === label);
    invariant(swatch && insideFrame(swatch, popup.region),
      `${scope}: real popup did not expose a reachable ${label} swatch`);
    const selected = await activateControl(bidi, context, swatch);
    assertRouteCallback(selected, "set_preset_tray_color", scope);
    invariant((selected.callback_trace?.after?.last_args ?? "").endsWith(`| ${label}`),
      `${scope}: tray-colour callback did not preserve the selected hex: ${JSON.stringify(selected.callback_trace?.after)}`);
    await waitForPopupRegionClosed(bidi, context, scope, "preset-tray-color-region",
      semanticTreeFingerprint(popup.controls));
    actions += 2;
  }
  return actions;
}

async function runConstrainedPopoverAcceptance(bidi, context) {
  // Every popup route is exercised at minimum supported width, max text
  // scale and both translations/DPRs; a wide desktop catches the opposite
  // placement extreme. The action itself always goes through Slint's actual
  // accessibility bridge, never the preview fixture dispatcher.
  const scenarios = [
    { id: "uk-min", width: 780, height: 600, dpr: 1, languageIndex: 0, fontIndex: 4 },
    { id: "en-min-dpr2", width: 780, height: 600, dpr: 2, languageIndex: 1, fontIndex: 4 },
    { id: "en-wide", width: 1920, height: 1080, dpr: 1, languageIndex: 1, fontIndex: 2 },
  ];
  let interactions = 0;
  for (const [index, scenario] of scenarios.entries()) {
    const rootScope = `constrained popovers ${scenario.id}`;

    await prepareConstrainedSurface(bidi, context, scenario, 1, `${rootScope} main selector`);
    const previewSelection = await routeSelect(bidi, context, `${rootScope} main selector`,
      { role: "combobox", accessibleId: "performance-preset-selector" },
      { selected: false });
    invariant(previewSelection.result.after?.selected_preset?.index
        !== previewSelection.result.before?.selected_preset?.index,
    `${rootScope}: preset selector did not commit its controlled selection`);
    const previewCallback = await waitForAuditState(bidi, context,
      "state.audit?.last_callback === 'preview_preset'", bidi.timeoutMs);
    invariant(!previewCallback.timeout,
      `${rootScope}: preset preview debounce did not reach the production callback`);
    interactions += 1;

    await prepareConstrainedSurface(bidi, context, scenario, 1, `${rootScope} new cancel`);
    const newPopup = await openPopupRegion(bidi, context, `${rootScope} new cancel`,
      "preset-new-trigger", "preset-new-form", [
        "preset-new-name-input", "preset-new-source-selector",
        "preset-new-cancel", "preset-new-create",
      ]);
    const newSource = await routeSelect(bidi, context, `${rootScope} new source`,
      { role: "combobox", accessibleId: "preset-new-source-selector" },
      { selected: false });
    await routeText(bidi, context, `${rootScope} new draft`,
      { role: "text-input", accessibleId: "preset-new-name-input" }, "Browser popup cancel");
    const cancelled = await routeAction(bidi, context, `${rootScope} cancel`,
      { role: "button", accessibleId: "preset-new-cancel" });
    assertNoCallback(cancelled.result, `${rootScope} new cancel`);
    await waitForPopupRegionClosed(bidi, context, `${rootScope} new cancel`, "preset-new-form",
      semanticTreeFingerprint(newSource.controls));
    interactions += 3;

    await prepareConstrainedSurface(bidi, context, scenario, 1, `${rootScope} source`);
    const actionsPopup = await openPopupRegion(bidi, context, `${rootScope} source menu`,
      "preset-actions-trigger", "preset-actions-region", ["preset-source-trigger"]);
    const sourceOpened = await routeAction(bidi, context, `${rootScope} source submenu`,
      { role: "button", accessibleId: "preset-source-trigger" });
    await waitForPopupRegion(bidi, context, `${rootScope} source popup`, "preset-source-region",
      semanticTreeFingerprint(actionsPopup.controls), ["preset-source-selector"]);
    await routeSelect(bidi, context, `${rootScope} source select`,
      { role: "combobox", accessibleId: "preset-source-selector" },
      { selected: false, occurrence: 1 }, "load_preset_source");
    void sourceOpened;
    interactions += 2;

    await prepareConstrainedSurface(bidi, context, scenario, 1, `${rootScope} clone`);
    const cloneMenu = await openPopupRegion(bidi, context, `${rootScope} clone menu`,
      "preset-actions-trigger", "preset-actions-region", ["preset-clone-trigger"]);
    const cloneOpened = await routeAction(bidi, context, `${rootScope} clone open`,
      { role: "button", accessibleId: "preset-clone-trigger" });
    await waitForPopupRegion(bidi, context, `${rootScope} clone popup`, "preset-clone-form",
      semanticTreeFingerprint(cloneMenu.controls), [
        "preset-clone-name-input", "preset-clone-submit",
      ]);
    await routeText(bidi, context, `${rootScope} clone name`,
      { role: "text-input", accessibleId: "preset-clone-name-input" }, `Browser clone ${index}`);
    await routeAction(bidi, context, `${rootScope} clone submit`,
      { role: "button", accessibleId: "preset-clone-submit" }, "clone_preset");
    void cloneOpened;
    interactions += 3;

    await prepareConstrainedSurface(bidi, context, scenario, 1, `${rootScope} rename`);
    const renameMenu = await openPopupRegion(bidi, context, `${rootScope} rename menu`,
      "preset-actions-trigger", "preset-actions-region", ["preset-rename-trigger"]);
    const renameOpened = await routeAction(bidi, context, `${rootScope} rename open`,
      { role: "button", accessibleId: "preset-rename-trigger" });
    await waitForPopupRegion(bidi, context, `${rootScope} rename popup`, "preset-rename-form",
      semanticTreeFingerprint(renameMenu.controls), [
        "preset-rename-name-input", "preset-rename-submit",
      ]);
    await routeText(bidi, context, `${rootScope} rename name`,
      { role: "text-input", accessibleId: "preset-rename-name-input" }, `Browser rename ${index}`);
    await routeAction(bidi, context, `${rootScope} rename submit`,
      { role: "button", accessibleId: "preset-rename-submit" }, "rename_preset");
    void renameOpened;
    interactions += 3;

    await prepareConstrainedSurface(bidi, context, scenario, 1, `${rootScope} tray colour`);
    const colorPopup = await openPopupRegion(bidi, context, `${rootScope} tray colour`,
      "preset-tray-color-trigger", "preset-tray-color-region", [
        "preset-tray-color-input", "preset-tray-color-default", "preset-tray-color-apply",
      ]);
    const visibleSwatches = colorPopup.popupActions.filter((control) => control.role === "radio-button");
    invariant(visibleSwatches.length > 0,
      `${rootScope}: tray-colour popup exposes no reachable swatches`);
    if (index === 0) {
      await routeText(bidi, context, `${rootScope} manual tray colour`,
        { role: "text-input", accessibleId: "preset-tray-color-input" }, "#7C5CFF");
      await routeAction(bidi, context, `${rootScope} apply tray colour`,
        { role: "button", accessibleId: "preset-tray-color-apply" }, "set_preset_tray_color");
    } else if (index === 1) {
      await routeAction(bidi, context, `${rootScope} reset tray colour`,
        { role: "button", accessibleId: "preset-tray-color-default" }, "set_preset_tray_color");
    } else {
      const alternate = visibleSwatches.find((control) => control.checked === false)
        ?? visibleSwatches[0];
      const selected = await activateControl(bidi, context, alternate);
      assertRouteCallback(selected, "set_preset_tray_color", `${rootScope} select tray swatch`);
    }
    interactions += index === 0 ? 3 : 2;
  }

  // Regression for the controlled AppSelect contract: this must retain the
  // source selected inside the form rather than silently submitting index 0.
  const scenario = scenarios[2];
  const scope = "controlled new-preset source";
  await prepareConstrainedSurface(bidi, context, scenario, 1, scope);
  await openPopupRegion(bidi, context, scope, "preset-new-trigger", "preset-new-form", [
    "preset-new-name-input", "preset-new-source-selector",
    "preset-new-cancel", "preset-new-create",
  ]);
  await routeSelect(bidi, context, `${scope} choose source`,
    { role: "combobox", accessibleId: "preset-new-source-selector" }, { selected: false });
  await routeText(bidi, context, `${scope} name`,
    { role: "text-input", accessibleId: "preset-new-name-input" }, "Browser selected source");
  const created = await routeAction(bidi, context, `${scope} create`,
    { role: "button", accessibleId: "preset-new-create" }, "create_preset");
  invariant(/ \| [1-9]\d*$/.test(created.result.callback_trace?.after?.last_args ?? ""),
    `${scope}: Create used the default source after a real selector choice: ${JSON.stringify(created.result.callback_trace?.after)}`);
  interactions += 3;

  // A global tray warning shortens the Performance page. Its popup bounds
  // must use that *actual* page height rather than a toolbar-local estimate;
  // otherwise a long menu/palette drops below a 600px window.
  const warningScope = "constrained popovers uk-min tray warning";
  const warningScenario = scenarios[0];
  await prepareConstrainedSurface(bidi, context, warningScenario, 1, warningScope,
    "performance-tray-warning");
  await openPopupRegion(bidi, context, `${warningScope} actions menu`,
    "preset-actions-trigger", "preset-actions-region", ["preset-source-trigger"]);
  interactions += 1;
  await prepareConstrainedSurface(bidi, context, warningScenario, 1, warningScope,
    "performance-tray-warning");
  await openPopupRegion(bidi, context, `${warningScope} tray colour`,
    "preset-tray-color-trigger", "preset-tray-color-region", [
      "preset-tray-color-input", "preset-tray-color-default", "preset-tray-color-apply",
    ]);
  await routeAction(bidi, context, `${warningScope} reset tray colour`,
    { role: "button", accessibleId: "preset-tray-color-default" }, "set_preset_tray_color");
  interactions += 2;
  interactions += await runFullTrayPaletteAcceptance(bidi, context);
  await resetScenarioFixtures(bidi, context);
  return interactions;
}

async function prepareCoverageFixture(bidi, context, scenario, fixture, scope) {
  await setLogicalViewport(bidi, context, scenario.width, scenario.height, scenario.dpr);
  const viewport = await waitForAuditState(bidi, context,
    viewportPredicate(scenario.width, scenario.height, scenario.dpr), bidi.timeoutMs);
  invariant(!viewport.timeout, `${scope}: viewport did not settle`);
  await prepareControlSurface(bidi, context, {
    name: scope,
    page: fixture.page,
    languageIndex: scenario.languageIndex,
    fontIndex: scenario.fontIndex,
  });
  const setup = await auditAction(bidi, context, "set_coverage_fixture", { text: fixture.id });
  invariant(setup?.ok === true, `${scope}: could not set ${fixture.id}: ${JSON.stringify(setup)}`);
  const snapshot = await waitForAuditState(bidi, context,
    `state.page === ${fixture.page}
      && state.pages?.[state.page_name]?.layout_ok === true
      && state.pages?.[state.page_name]?.horizontal_overflow === false`,
    bidi.timeoutMs,
  );
  invariant(!snapshot.timeout, `${scope}: ${fixture.id} did not settle`);
  const controls = assertControlInventory(snapshot.inventory, `${scope}: ${fixture.id}`);
  assertHorizontalContainment(controls, scenario.width, `${scope}: ${fixture.id}`);
  assertActionControlsDoNotOverlap(controls, `${scope}: ${fixture.id}`);
  return snapshot;
}

const DASHBOARD_STORAGE_METRICS = [
  {
    key: "capacity",
    elementId: "StorageTelemetryCard::capacity-meter",
    valueFields: ["capacity"],
  },
  {
    key: "utilization",
    elementId: "StorageTelemetryCard::utilization-meter",
    valueFields: ["utilization"],
  },
  {
    key: "temperature",
    elementId: "StorageTelemetryCard::temperature-meter",
    valueFields: ["temperature"],
  },
  {
    key: "io",
    elementId: "StorageTelemetryCard::io-meter",
    valueFields: ["read_rate", "write_rate"],
  },
];

function dashboardStorageCoverageKey(title, metric) {
  return `${title}\u0000${metric}`;
}

function dashboardStorageEntries(state, scope) {
  const entries = state.dashboard?.storage_entries;
  invariant(Array.isArray(entries)
      && entries.length === state.dashboard?.storage_count
      && entries.length >= 5,
  `${scope}: dashboard-many omitted deterministic storage entries: ${JSON.stringify(state.dashboard)}`);
  for (const [index, entry] of entries.entries()) {
    invariant(entry && typeof entry === "object"
        && ["title", "capacity", "utilization", "temperature", "read_rate", "write_rate"]
          .every((field) => typeof entry[field] === "string" && entry[field].length > 0),
    `${scope}: storage entry ${index} has incomplete semantic fixture data: ${JSON.stringify(entry)}`);
  }
  return entries;
}

function centerIsInsideViewport(control, state) {
  const { geometry } = control;
  const width = state.viewport?.width;
  const height = state.viewport?.height;
  const centerX = geometry.x + geometry.width / 2;
  const centerY = geometry.y + geometry.height / 2;
  return Number.isFinite(width) && Number.isFinite(height)
    && centerX >= 0 && centerX <= width && centerY >= 0 && centerY <= height;
}

function collectDashboardStorageCoverage(snapshot, entries, seen, ordered, scope) {
  const controls = assertControlInventory(snapshot.inventory, scope);
  const visible = controls.filter((control) => centerIsInsideViewport(control, snapshot.state));
  for (const entry of entries) {
    const title = visible.find((control) =>
      control.element_id === "StorageTelemetryCard::storage-title"
        && control.label === entry.title);
    if (title) {
      assertHorizontalContainment([title], snapshot.state.viewport.width,
        `${scope}: ${JSON.stringify(entry.title)} title`);
      seen.add(dashboardStorageCoverageKey(entry.title, "title"));
    }

    const rows = new Map();
    for (const metric of DASHBOARD_STORAGE_METRICS) {
      const row = visible.find((control) =>
        control.element_id === metric.elementId
          && control.label.includes(entry.title)
          && metric.valueFields.every((field) => control.label.includes(entry[field])));
      if (!row) continue;
      assertHorizontalContainment([row], snapshot.state.viewport.width,
        `${scope}: ${JSON.stringify(entry.title)} ${metric.key}`);
      rows.set(metric.key, row);
      seen.add(dashboardStorageCoverageKey(entry.title, metric.key));
    }
    if (DASHBOARD_STORAGE_METRICS.every((metric) => rows.has(metric.key))) {
      const positions = DASHBOARD_STORAGE_METRICS.map((metric) => rows.get(metric.key).geometry.y);
      invariant(positions.every((position, index) => index === 0 || position > positions[index - 1]),
        `${scope}: ${JSON.stringify(entry.title)} metric rows are not capacity/utilization/temperature/I/O ordered: ${JSON.stringify(positions)}`);
      ordered.add(entry.title);
    }
  }
}

async function scrollDashboardByWheel(bidi, context, deltaY, scope) {
  // Browser-generated wheel input is deliberately used instead of a script
  // mutation or synthetic DOM event: it exercises the production ScrollView
  // routing and exposes real materialization as its scroll offset changes.
  const point = await evaluateJson(bidi, context, `(() => {
    const canvas = document.querySelector("canvas");
    const rect = canvas?.getBoundingClientRect();
    const state = window.legionixAudit?.state?.();
    if (!rect || !state?.viewport) return null;
    // BiDi's emulated HiDPI surface is physically wider than Slint's logical
    // window. Winit stores DOM offsetX/Y directly as its logical cursor
    // position, so real pointer input must use the product's logical point
    // rather than scaling it through canvas CSS dimensions. This page gutter
    // is inside the Dashboard ScrollView but clear of the telemetry controls.
    return {
      x: Math.round(Math.max(0, state.viewport.width - 40)),
      y: Math.round(Math.min(300, Math.max(80, state.viewport.height / 2))),
      width: rect.width,
      height: rect.height,
    };
  })()`);
  invariant(point && point.width > 0 && point.height > 0,
    `${scope}: dashboard canvas has no wheel target`);
  // Read-only DOM instrumentation distinguishes a BiDi delivery failure from
  // a Slint hit-testing/scroll-routing failure. It only observes the real
  // pointer and wheel events below; it never dispatches or changes an event.
  const probeBefore = await evaluateJson(bidi, context, `(() => {
    const canvas = document.querySelector("canvas");
    const rect = canvas?.getBoundingClientRect();
    const key = "__legionixDashboardWheelProbe";
    if (!canvas || !rect) return null;
    if (!window[key]) {
      const probe = { pointer_moves: 0, wheels: 0, pointer: null, wheel: null };
      canvas.addEventListener("pointermove", (event) => {
        probe.pointer_moves += 1;
        probe.pointer = { x: event.clientX, y: event.clientY, target: event.target?.tagName ?? null };
      }, true);
      canvas.addEventListener("wheel", (event) => {
        probe.wheels += 1;
        probe.wheel = {
          x: event.clientX,
          y: event.clientY,
          delta_y: event.deltaY,
          target: event.target?.tagName ?? null,
        };
      }, { capture: true, passive: true });
      window[key] = probe;
    }
    const state = window.legionixAudit?.state?.();
    const logical = state?.viewport ? { x: ${point.x}, y: ${point.y} } : null;
    const controls = window.legionixAudit?.controls?.()?.controls ?? [];
    const controls_at_point = logical ? controls
      .filter((control) => control.geometry
        && logical.x >= control.geometry.x && logical.x <= control.geometry.x + control.geometry.width
        && logical.y >= control.geometry.y && logical.y <= control.geometry.y + control.geometry.height)
      .map((control) => ({ label: control.label, role: control.role, accessible_id: control.accessible_id }))
      .slice(0, 8)
      : [];
    return {
      ...window[key],
      hit: document.elementFromPoint(${point.x}, ${point.y})?.tagName ?? null,
      logical,
      controls_at_point,
    };
  })()`);
  // Slint's wasm/winit adapter routes wheel deltas at its last real pointer
  // position, not at WheelEvent DOM coordinates. Keep the move and wheel in
  // one synchronized input sequence: `releaseActions` between them resets
  // Firefox's device state before winit can use that cursor location.
  await bidi.command("input.performActions", {
    context,
    actions: [
      {
        type: "pointer",
        id: "legionix-dashboard-storage-pointer",
        parameters: { pointerType: "mouse" },
        actions: [
          {
            type: "pointerMove",
            origin: "viewport",
            x: point.x,
            y: point.y,
            duration: 0,
          },
          { type: "pause", duration: 0 },
        ],
      },
      {
        type: "wheel",
        id: "legionix-dashboard-storage-wheel",
        actions: [
          { type: "pause", duration: 0 },
          {
            type: "scroll",
            origin: "viewport",
            x: point.x,
            y: point.y,
            deltaX: 0,
            deltaY,
            duration: 100,
          },
        ],
      },
    ],
  });
  await bidi.command("input.releaseActions", { context });
  const probeAfter = await evaluateJson(bidi, context,
    `({ ...window.__legionixDashboardWheelProbe })`);
  return { point, before: probeBefore, after: probeAfter };
}

async function stepDashboardScroll(bidi, context, snapshot, direction, scope) {
  const priorY = snapshot.state.dashboard?.scroll_viewport_y;
  invariant(Number.isFinite(priorY),
    `${scope}: dashboard omitted its real scroll offset: ${JSON.stringify(snapshot.state.dashboard)}`);
  // Winit negates a DOM wheel delta before Slint applies it. A browser
  // wheel-down therefore makes the ScrollView coordinate negative.
  const inputEvidence = await scrollDashboardByWheel(bidi, context, direction * 240, scope);
  const current = await waitForAuditState(bidi, context,
    `state.page === 0 && Number.isFinite(state.dashboard?.scroll_viewport_y)
      && ${direction > 0
        ? `state.dashboard.scroll_viewport_y < ${priorY - 0.5}`
        : `state.dashboard.scroll_viewport_y > ${priorY + 0.5}`}`,
    Math.min(bidi.timeoutMs, 3_000),
    snapshot.semantic_tree_fingerprint,
  );
  invariant(!current.timeout,
    `${scope}: real browser wheel did not move Dashboard ScrollView from ${priorY}: ${JSON.stringify({
      page: current.state?.page,
      dashboard: current.state?.dashboard,
      input: inputEvidence,
    })}`);
  return current;
}

async function moveDashboardScrollTo(bidi, context, snapshot, target, scope) {
  let current = snapshot;
  for (let step = 0; step < 64; step += 1) {
    const viewportY = current.state.dashboard?.scroll_viewport_y;
    invariant(Number.isFinite(viewportY),
      `${scope}: dashboard omitted its real scroll offset: ${JSON.stringify(current.state.dashboard)}`);
    if (target === "top" ? viewportY >= -0.5
      : viewportY <= current.state.dashboard?.scroll_bottom_y + 0.5) return current;
    const direction = target === "top" ? -1 : 1;
    current = await stepDashboardScroll(bidi, context, current, direction,
      `${scope} step ${step}`);
  }
  throw new Error(`${scope}: Dashboard ScrollView did not reach its ${target} bound after 64 real wheel steps`);
}

async function runDashboardStorageScrollAcceptance(bidi, context, initialSnapshot, scope) {
  const entries = dashboardStorageEntries(initialSnapshot.state, scope);
  invariant(initialSnapshot.state.dashboard?.scroll_bottom_y < -0.5,
    `${scope}: dense storage fixture does not actually overflow the Dashboard ScrollView`);

  let snapshot = await moveDashboardScrollTo(bidi, context, initialSnapshot, "top", scope);
  invariant(snapshot.state.dashboard?.scroll_viewport_y >= -0.5,
    `${scope}: Dashboard did not reach its real top offset`);
  const seen = new Set();
  const ordered = new Set();
  for (let step = 0; step < 64; step += 1) {
    collectDashboardStorageCoverage(snapshot, entries, seen, ordered,
      `${scope}: visible storage step ${step}`);
    const viewportY = snapshot.state.dashboard.scroll_viewport_y;
    const bottomY = snapshot.state.dashboard.scroll_bottom_y;
    if (viewportY <= bottomY + 0.5) break;
    snapshot = await stepDashboardScroll(bidi, context, snapshot, 1,
      `${scope}: down walk ${step}`);
  }

  const missing = entries.flatMap((entry) => ["title", ...DASHBOARD_STORAGE_METRICS.map((metric) => metric.key)]
    .filter((metric) => !seen.has(dashboardStorageCoverageKey(entry.title, metric)))
    .map((metric) => `${entry.title}:${metric}`));
  invariant(missing.length === 0,
    `${scope}: real Dashboard scroll never materialized expected storage semantics: ${missing.join(", ")}`);
  invariant(ordered.size === entries.length,
    `${scope}: full metric ordering was not simultaneously visible for: ${entries
      .filter((entry) => !ordered.has(entry.title)).map((entry) => entry.title).join(", ")}`);

  snapshot = await moveDashboardScrollTo(bidi, context, snapshot, "top", `${scope}: restore top`);
  invariant(snapshot.state.dashboard?.scroll_viewport_y >= -0.5,
    `${scope}: Dashboard wheel restoration did not reach the top`);
  return { entries: entries.length, samples: seen.size };
}

async function assertDisabledCameraPrivacyAcceptance(bidi, context, snapshot, scope) {
  // The capability lives in the Dashboard's lower quick-action document.
  // Reach it with the same real wheel path used for dynamic storage rather
  // than treating an offscreen virtualized control as absent.
  const revealed = await moveDashboardScrollTo(bidi, context, snapshot, "bottom",
    `${scope}: reveal Camera Privacy`);
  const controls = assertControlInventory(revealed.inventory, scope);
  const switches = controls.filter((control) => control.role === "switch"
    && control.enabled === false && control.checked === false
    && control.actions?.default === true);
  invariant(switches.length === 1,
    `${scope}: expected exactly one disabled/off Camera Privacy switch, found ${switches.length}: ${JSON.stringify(switches)}`);
  const cameraSwitch = switches[0];
  const before = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const rejected = await rawControlAction(bidi, context, cameraSwitch);
  invariant(rejected?.ok === false && rejected.error === "control is disabled",
    `${scope}: disabled Camera Privacy switch was not rejected: ${JSON.stringify(rejected)}`);
  const forced = await forceDisabledControlAction(bidi, context, cameraSwitch);
  invariant(forced?.ok === true
      && forced.dispatch === "forced_actual_accessible_control_action",
  `${scope}: forced Camera Privacy action did not reach the actual disabled control: ${JSON.stringify(forced)}`);
  invariant(!callbackAdvanced(forced),
    `${scope}: disabled Camera Privacy switch emitted a backend callback: ${JSON.stringify(forced.callback_trace)}`);
  const after = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  invariant(after.dashboard?.camera_privacy_enabled === false
      && after.dashboard?.camera_privacy === false
      && functionalStateFingerprint(after) === functionalStateFingerprint(before),
  `${scope}: disabled Camera Privacy action changed product state: ${JSON.stringify({ before, after })}`);
  await moveDashboardScrollTo(bidi, context, revealed, "top",
    `${scope}: restore Dashboard top`);
}

async function runCapabilityAndCardinalityAcceptance(bidi, context) {
  const narrow = { width: 780, height: 600, dpr: 2, languageIndex: 0, fontIndex: 4 };
  const wide = { width: 1920, height: 1080, dpr: 1, languageIndex: 1, fontIndex: 2 };
  const fixtures = [
    {
      id: "graphics-unavailable", page: 5,
      assert: (state) => invariant(state.graphics?.state_available === false
        && state.graphics?.has_dgpu === false,
      `graphics-unavailable: wrong fallback state ${JSON.stringify(state.graphics)}`),
    },
    {
      id: "graphics-no-dgpu", page: 5,
      assert: (state) => invariant(state.graphics?.state_available === true
        && state.graphics?.has_dgpu === false && state.graphics?.has_igpu === true,
      `graphics-no-dgpu: wrong topology ${JSON.stringify(state.graphics)}`),
    },
    {
      id: "graphics-no-nvidia", page: 5,
      assert: (state) => invariant(state.graphics?.has_dgpu === true
        && state.graphics?.has_nvidia_dgpu === false,
      `graphics-no-nvidia: wrong topology ${JSON.stringify(state.graphics)}`),
    },
    {
      id: "graphics-no-nvidia-blacklisted", page: 5,
      assert: (state) => invariant(state.graphics?.has_nvidia_dgpu === false
        && state.graphics?.nvidia_boot_blacklisted === true,
      `graphics-no-nvidia-blacklisted: undoable boot policy disappeared ${JSON.stringify(state.graphics)}`),
    },
    {
      id: "graphics-no-igpu-active", page: 5,
      assert: (state) => invariant(state.graphics?.has_igpu === false
        && state.graphics?.has_nvidia_dgpu === true
        && state.graphics?.nvidia_loaded === true,
      `graphics-no-igpu-active: unsafe single-GPU state drifted ${JSON.stringify(state.graphics)}`),
    },
    {
      id: "graphics-switching", page: 5,
      assert: (state) => invariant(state.graphics?.mode_switching === true
        && state.graphics?.nvidia_switching === true
        && state.graphics?.framebuffer_switching === true,
      `graphics-switching: controls did not expose transition state ${JSON.stringify(state.graphics)}`),
    },
    {
      id: "dashboard-empty", page: 0,
      assert: (state) => invariant(state.dashboard?.gpu_count === 0
        && state.dashboard?.fan_count === 0 && state.dashboard?.storage_count === 0
        && state.dashboard?.layout_ok === true,
      `dashboard-empty: empty cardinality layout failed ${JSON.stringify(state.dashboard)}`),
    },
    {
      id: "dashboard-many", page: 0,
      assert: (state) => invariant(state.dashboard?.gpu_count === 3
        && state.dashboard?.fan_count >= 5 && state.dashboard?.storage_count >= 5
        && state.dashboard?.gpu_cards_stacked === true
        && state.dashboard?.layout_ok === true,
      `dashboard-many: dynamic collection layout failed ${JSON.stringify(state.dashboard)}`),
    },
    {
      id: "dashboard-camera-privacy-unsupported", page: 0,
      assert: (state) => invariant(state.dashboard?.camera_privacy_enabled === false
        && state.dashboard?.camera_privacy === false,
      `dashboard-camera-privacy-unsupported: wrong disabled capability state ${JSON.stringify(state.dashboard)}`),
    },
    {
      id: "battery-absent", page: 2,
      assert: (state) => invariant(state.battery?.has_battery_power === false
        && state.battery?.has_system_power === false && state.battery?.has_rapid_charge === false,
      `battery-absent: absent capability state failed ${JSON.stringify(state.battery)}`),
    },
    {
      id: "performance-empty-or-unsupported", page: 1,
      assert: (state) => invariant(state.performance?.preset_count === 0
        && state.performance?.cpu_attr_count === 0 && state.performance?.gpu_attr_count === 0
        && state.performance?.fan_curve_point_count === 0
        && state.performance?.fan_curve_supported === false,
      `performance-empty-or-unsupported: capability fallback failed ${JSON.stringify(state.performance)}`),
    },
    {
      id: "performance-fan-curve-non-custom-available", page: 1,
      assert: (state) => invariant(state.performance?.fan_curve_supported === true
        && state.performance?.custom_profile_active === false
        && state.performance?.custom_profile_available === true
        && state.performance?.fan_curve_dirty === true,
      `performance-fan-curve-non-custom-available: guarded curve state drifted ${JSON.stringify(state.performance)}`),
    },
    {
      id: "performance-fan-curve-non-custom-unavailable", page: 1,
      assert: (state) => invariant(state.performance?.fan_curve_supported === true
        && state.performance?.custom_profile_active === false
        && state.performance?.custom_profile_available === false
        && state.performance?.fan_curve_dirty === true,
      `performance-fan-curve-non-custom-unavailable: unavailable guard drifted ${JSON.stringify(state.performance)}`),
    },
    {
      id: "performance-no-presets", page: 1,
      assert: (state) => invariant(state.performance?.preset_count === 0,
      `performance-no-presets: reduced preset model did not apply ${JSON.stringify(state.performance)}`),
    },
    {
      id: "settings-tray-unavailable-no-gnome", page: 3,
      assert: (state) => invariant(state.settings?.tray_available === false
        && state.settings?.tray_missing_gnome === false
        && typeof state.settings?.tray_warning === "string"
        && state.settings.tray_warning.length > 0,
      `settings-tray-unavailable-no-gnome: host-only warning state drifted ${JSON.stringify(state.settings)}`),
    },
  ];
  let states = 0;
  for (const fixture of fixtures) {
    const snapshot = await prepareCoverageFixture(bidi, context, narrow, fixture,
      `capability narrow ${fixture.id}`);
    fixture.assert(snapshot.state);
    if (fixture.id === "dashboard-many") {
      await runDashboardStorageScrollAcceptance(
        bidi, context, snapshot, `capability narrow ${fixture.id}`,
      );
    }
    if (fixture.id === "dashboard-camera-privacy-unsupported") {
      await assertDisabledCameraPrivacyAcceptance(
        bidi, context, snapshot, `capability narrow ${fixture.id}`,
      );
    }
    states += 1;
  }
  const manyWide = await prepareCoverageFixture(bidi, context, wide,
    fixtures.find((fixture) => fixture.id === "dashboard-many"),
    "capability wide dashboard-many");
  fixtures.find((fixture) => fixture.id === "dashboard-many").assert(manyWide.state);
  await runDashboardStorageScrollAcceptance(
    bidi, context, manyWide, "capability wide dashboard-many",
  );
  states += 1;
  await resetScenarioFixtures(bidi, context);
  return states;
}

const REDUCED_PRESET_ACTIONS = [
  { accessibleId: "preset-import-file-action", callback: "import_file" },
  { accessibleId: "preset-import-llt-action", callback: "import_llt" },
  { accessibleId: "preset-export-all-action", callback: "export_all_presets" },
];

async function openReducedPresetActions(bidi, context, scope, prior = null) {
  const opened = await routeAction(bidi, context, `${scope} open`, {
    role: "button", accessibleId: "preset-actions-trigger",
  });
  const controls = await routeInventory(bidi, context, `${scope} menu`,
    `controls.some((control) => control.role === 'region'
      && control.accessible_id === 'preset-actions-region')`,
    prior ?? semanticTreeFingerprint(opened.controls));
  const region = controls.find((control) => control.role === "region"
    && control.accessible_id === "preset-actions-region");
  invariant(region, `${scope}: reduced preset menu has no semantic region`);
  const actions = controls.filter((control) => control.role === "button"
    && control.enabled === true && control.actions?.default === true
    && REDUCED_PRESET_ACTIONS.some((action) => action.accessibleId === control.accessible_id));
  invariant(actions.length === 3,
    `${scope}: no-presets menu must retain exactly import/import-LLT/export-all: ${JSON.stringify(actions)}`);
  assertViewportContainment(region, (await evaluateJson(bidi, context,
    "window.legionixAudit.state()")).viewport.width,
  (await evaluateJson(bidi, context, "window.legionixAudit.state()")).viewport.height,
  `${scope}: reduced menu`);
  assertActionControlsDoNotOverlap(actions, `${scope}: reduced menu actions`);
  return { controls, region, actions };
}

async function runConditionalRouteAcceptance(bidi, context) {
  // Conditional UI must be tested through the rendered production surface,
  // not merely asserted from fixture properties. These checks own state
  // replacements/guarded branches that do not map one-to-one to the 71
  // direct daemon callback routes.
  let actions = 0;
  let states = 0;

  for (const scenario of [
    {
      id: "dashboard", page: 0, width: 1180, height: 2400, dpr: 1,
      languageIndex: 1, fontIndex: 1,
      enableLabel: "Enable discrete graphics", gpuLabel: "GPU mode",
    },
    {
      id: "graphics", page: 5, width: 780, height: 600, dpr: 2,
      languageIndex: 0, fontIndex: 4,
      enableLabel: "Увімкнути дискретну відеокарту", gpuLabel: "Режим GPU",
    },
  ]) {
    const scope = `recovery in progress ${scenario.id}`;
    await setLogicalViewport(bidi, context, scenario.width, scenario.height, scenario.dpr);
    const viewport = await waitForAuditState(bidi, context,
      viewportPredicate(scenario.width, scenario.height, scenario.dpr), bidi.timeoutMs);
    invariant(!viewport.timeout, `${scope}: viewport did not settle`);
    await prepareControlSurface(bidi, context, {
      name: scope,
      page: scenario.page,
      languageIndex: scenario.languageIndex,
      fontIndex: scenario.fontIndex,
      graphicsRecovery: true,
      graphicsRecoveryEnabling: true,
    });
    const state = await evaluateJson(bidi, context, "window.legionixAudit.state()");
    const controls = assertControlInventory(await controlInventory(bidi, context), scope);
    const recovery = controls.find((control) => control.role === "button"
      && control.label === scenario.enableLabel);
    invariant(recovery?.enabled === false && recovery.actions?.default === true
        && state.graphics?.can_enable_discrete_graphics === true
        && state.graphics?.discrete_graphics_enabling === true
        && !controls.some((control) => control.role === "combobox" && control.label === scenario.gpuLabel),
    `${scope}: enabling state did not replace and disable the recovery control: ${JSON.stringify({ recovery, graphics: state.graphics })}`);
    const rejected = await rawControlAction(bidi, context, recovery);
    invariant(rejected?.ok === false && rejected.error === "control is disabled",
      `${scope}: in-progress recovery action was not gated: ${JSON.stringify(rejected)}`);
    assertHorizontalContainment(controls, scenario.width, scope);
    assertActionControlsDoNotOverlap(controls, scope);
    states += 1;
  }

  const tall = { width: 1180, height: 2400, dpr: 1, languageIndex: 1, fontIndex: 1 };
  await setLogicalViewport(bidi, context, tall.width, tall.height, tall.dpr);
  const tallViewport = await waitForAuditState(bidi, context,
    viewportPredicate(tall.width, tall.height, tall.dpr), bidi.timeoutMs);
  invariant(!tallViewport.timeout, "conditional route acceptance tall viewport did not settle");

  const loadingScope = "dGPU loading dialog";
  await prepareControlSurface(bidi, context, {
    name: loadingScope, page: 5, languageIndex: 1, fontIndex: 1,
    dgpu: { variant: "loading", tab: 0, mode: 0 },
  });
  const loadingState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const loadingControls = assertControlInventory(await controlInventory(bidi, context), loadingScope);
  const loadingRefresh = loadingControls.find((control) => control.accessible_id === "dgpu-refresh");
  const loadingCloseControl = loadingControls.find((control) => control.accessible_id === "dgpu-close");
  invariant(loadingState.dgpu_dialog?.loading === true
      && loadingControls.some((control) => control.role === "groupbox"
        && control.accessible_id === "dgpu-consumers-dialog")
      && loadingControls.filter((control) => control.role === "tab").length === 2
      && loadingControls.some((control) => control.role === "text"
        && control.label === "Checking applications and protected processes…")
      && !loadingControls.some((control) => control.accessible_id.startsWith("dgpu-toggle-details-"))
      && loadingRefresh?.enabled === false
      && loadingCloseControl?.enabled === true,
  `${loadingScope}: loading body still exposed stale consumers: ${JSON.stringify({ state: loadingState.dgpu_dialog, controls: loadingControls })}`);
  const loadingClose = await routeAction(bidi, context, loadingScope,
    { role: "button", accessibleId: "dgpu-close" });
  assertNoCallback(loadingClose.result, `${loadingScope} close`);
  await waitForNoActiveOverlay(bidi, context, loadingScope,
    semanticTreeFingerprint(loadingClose.controls));
  actions += 1;
  states += 1;

  const fanAvailableScope = "fan curve non-Custom available";
  await prepareControlSurface(bidi, context, {
    name: fanAvailableScope, page: 1, languageIndex: 1, fontIndex: 1,
    coverageFixture: "performance-fan-curve-non-custom-available",
  });
  const fanAvailableState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const fanAvailableControls = assertControlInventory(await controlInventory(bidi, context), fanAvailableScope);
  invariant(fanAvailableState.performance?.fan_curve_supported === true
      && fanAvailableState.performance?.custom_profile_active === false
      && fanAvailableState.performance?.custom_profile_available === true
      && fanAvailableControls.some((control) => control.role === "text"
        && control.label.startsWith("Custom profile is required for a custom fan curve")),
  `${fanAvailableScope}: Custom-required notice is missing: ${JSON.stringify(fanAvailableState.performance)}`);
  await routeAction(bidi, context, fanAvailableScope,
    { role: "button", label: "Switch to Custom and apply" }, "set_fan_curve");
  actions += 1;
  states += 1;

  const fanUnavailableScope = "fan curve non-Custom unavailable";
  await prepareControlSurface(bidi, context, {
    name: fanUnavailableScope, page: 1, languageIndex: 1, fontIndex: 1,
    coverageFixture: "performance-fan-curve-non-custom-unavailable",
  });
  const fanUnavailableState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const fanUnavailableControls = assertControlInventory(await controlInventory(bidi, context), fanUnavailableScope);
  const fanUnavailableApply = fanUnavailableControls.find((control) => control.role === "button"
    && control.label === "Switch to Custom and apply");
  invariant(fanUnavailableState.performance?.fan_curve_supported === true
      && fanUnavailableState.performance?.custom_profile_active === false
      && fanUnavailableState.performance?.custom_profile_available === false
      && fanUnavailableApply?.enabled === false
      && fanUnavailableControls.some((control) => control.role === "text"
        && control.label.startsWith("This firmware does not expose the Custom profile")),
  `${fanUnavailableScope}: unavailable Custom guard is incomplete: ${JSON.stringify({ state: fanUnavailableState.performance, fanUnavailableApply })}`);
  const fanUnavailableRejected = await rawControlAction(bidi, context, fanUnavailableApply);
  invariant(fanUnavailableRejected?.ok === false && fanUnavailableRejected.error === "control is disabled",
    `${fanUnavailableScope}: unavailable curve apply was not gated: ${JSON.stringify(fanUnavailableRejected)}`);
  states += 1;

  const blacklistScope = "graphics absent NVIDIA blacklist undo";
  await prepareControlSurface(bidi, context, {
    name: blacklistScope, page: 5, languageIndex: 1, fontIndex: 1,
    coverageFixture: "graphics-no-nvidia-blacklisted",
  });
  const blacklistState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const blacklistControls = assertControlInventory(await controlInventory(bidi, context), blacklistScope);
  const blacklist = blacklistControls.find((control) => control.role === "switch"
    && control.label === "Future boots");
  invariant(blacklistState.graphics?.has_nvidia_dgpu === false
      && blacklistState.graphics?.nvidia_boot_blacklisted === true
      && blacklist?.checked === true && blacklist.enabled === true,
  `${blacklistScope}: checked boot-policy undo disappeared with NVIDIA absent: ${JSON.stringify({ state: blacklistState.graphics, blacklist })}`);
  const blacklistToggled = await routeAction(bidi, context, blacklistScope,
    { role: "switch", label: "Future boots", checked: true }, "set_nvidia_boot_blacklisted");
  const blacklistCleared = await waitForAuditState(bidi, context,
    `state.graphics?.nvidia_boot_blacklisted === false
      && !controls.some((control) => control.role === "switch"
        && control.label === "Future boots" && control.checked === true)`,
    bidi.timeoutMs, semanticTreeFingerprint(blacklistToggled.controls));
  invariant(!blacklistCleared.timeout,
    `${blacklistScope}: boot-policy undo did not visibly clear its checked state: ${JSON.stringify(blacklistCleared)}`);
  actions += 1;
  states += 1;

  const noIgpuScope = "graphics no iGPU safety lock";
  await prepareControlSurface(bidi, context, {
    name: noIgpuScope, page: 5, languageIndex: 1, fontIndex: 1,
    coverageFixture: "graphics-no-igpu-active",
  });
  const noIgpuState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const noIgpuControls = assertControlInventory(await controlInventory(bidi, context), noIgpuScope);
  const unsafeControls = [
    { role: "button", label: "Unload NVIDIA kernel modules" },
    { role: "button", label: "Deactivate discrete GPU" },
    { role: "switch", label: "Future boots" },
  ].map((spec) => noIgpuControls.find((control) => control.role === spec.role && control.label === spec.label));
  invariant(noIgpuState.graphics?.has_igpu === false
      && noIgpuState.graphics?.has_nvidia_dgpu === true
      && unsafeControls.every((control) => control?.enabled === false && control.actions?.default === true)
      && noIgpuControls.some((control) => control.role === "text"
        && control.label.startsWith("No integrated GPU detected.")),
  `${noIgpuScope}: unsafe controls were not locked: ${JSON.stringify({ state: noIgpuState.graphics, unsafeControls })}`);
  for (const control of unsafeControls) {
    const rejected = await rawControlAction(bidi, context, control);
    invariant(rejected?.ok === false && rejected.error === "control is disabled",
      `${noIgpuScope}: disabled ${control?.label} was actionable: ${JSON.stringify(rejected)}`);
  }
  states += 1;

  const reducedScope = "no-presets reduced actions menu";
  await prepareControlSurface(bidi, context, {
    name: reducedScope, page: 1, languageIndex: 1, fontIndex: 1,
    coverageFixture: "performance-no-presets",
  });
  const reducedInitial = await openReducedPresetActions(bidi, context, `${reducedScope} inventory`);
  invariant(new Set(reducedInitial.actions.map((control) => control.label)).size === 3,
    `${reducedScope}: retained actions must remain distinct: ${JSON.stringify(reducedInitial.actions)}`);
  const retainedCallbacks = new Set();
  for (const [index, action] of REDUCED_PRESET_ACTIONS.entries()) {
    let popup = reducedInitial;
    if (index > 0) {
      await prepareControlSurface(bidi, context, {
        name: `${reducedScope} ${action.accessibleId}`, page: 1, languageIndex: 1, fontIndex: 1,
        coverageFixture: "performance-no-presets",
      });
      popup = await openReducedPresetActions(bidi, context, `${reducedScope} ${action.accessibleId}`);
    }
    const control = popup.actions.find((candidate) => candidate.accessible_id === action.accessibleId);
    invariant(control, `${reducedScope}: retained action ${JSON.stringify(action.accessibleId)} disappeared`);
    const activated = await activateControl(bidi, context, control);
    invariant(callbackAdvanced(activated, [action.callback]),
      `${reducedScope}: ${action.accessibleId} did not route ${action.callback}: ${JSON.stringify(activated.callback_trace)}`);
    retainedCallbacks.add(activated.callback_trace.after.last_callback);
    await waitForPopupRegionClosed(bidi, context, `${reducedScope} ${action.accessibleId}`, "preset-actions-region",
      semanticTreeFingerprint(popup.controls));
    actions += 1;
  }
  invariant(REDUCED_PRESET_ACTIONS.every((action) => retainedCallbacks.has(action.callback)),
    `${reducedScope}: retained action callbacks are incomplete: ${[...retainedCallbacks].join(", ")}`);
  states += 1;

  const trayScope = "tray unavailable without GNOME extension";
  await setLogicalViewport(bidi, context, 780, 600, 2);
  const trayViewport = await waitForAuditState(bidi, context,
    viewportPredicate(780, 600, 2), bidi.timeoutMs);
  invariant(!trayViewport.timeout, `${trayScope}: viewport did not settle`);
  await prepareControlSurface(bidi, context, {
    name: trayScope, page: 3, languageIndex: 1, fontIndex: 4,
    coverageFixture: "settings-tray-unavailable-no-gnome",
  });
  const trayState = await evaluateJson(bidi, context, "window.legionixAudit.state()");
  const trayControls = assertControlInventory(await controlInventory(bidi, context), trayScope);
  invariant(trayState.settings?.tray_available === false
      && trayState.settings?.tray_missing_gnome === false
      && trayControls.some((control) => control.role === "text"
        && control.label === trayState.settings.tray_warning)
      && !trayControls.some((control) => control.role === "button"
        && control.label === "Install extension"),
  `${trayScope}: host-only warning exposed an irrelevant GNOME extension action: ${JSON.stringify({ state: trayState.settings, controls: trayControls })}`);
  assertHorizontalContainment(trayControls, 780, trayScope);
  states += 1;

  await resetScenarioFixtures(bidi, context);
  return { actions, states };
}

async function runDirectRouteDiscovery(
  bidi, context, languageIndex = 1, fontIndex = 1, startIndex = 0, endIndex = undefined,
) {
  // Use one supported tall native surface for interaction-route coverage so
  // every control inside a legitimate ScrollView becomes part of the real
  // accessibility tree. The size matrix separately verifies constrained
  // scrolling layouts; this pass verifies that no below-the-fold action is
  // silently unrouteable.
  await setLogicalViewport(bidi, context, 1180, 1500, 1);
  const surfaces = PAGE_CASES.map(([page, pageName]) => ({
    name: `route discovery ${pageName}`,
    page,
    languageIndex,
    fontIndex,
  }));
  surfaces.push(
    { name: "route discovery settings appearance", page: 3, settingsTab: 1, languageIndex, fontIndex },
    { name: "route discovery graphics recovery", page: 5, graphicsRecovery: true, languageIndex, fontIndex },
    { name: "route discovery dashboard graphics recovery", page: 0, graphicsRecovery: true, languageIndex, fontIndex },
    { name: "route discovery dashboard graphics reboot", page: 0, coverageFixture: "dashboard-graphics-reboot", languageIndex, fontIndex },
    { name: "route discovery performance firmware action", page: 1, coverageFixture: "performance-firmware", languageIndex, fontIndex },
    { name: "route discovery performance reset action", page: 1, coverageFixture: "performance-reset", languageIndex, fontIndex },
    { name: "route discovery performance non-Custom fan available", page: 1, coverageFixture: "performance-fan-curve-non-custom-available", languageIndex, fontIndex },
    { name: "route discovery performance non-Custom fan unavailable", page: 1, coverageFixture: "performance-fan-curve-non-custom-unavailable", languageIndex, fontIndex },
    { name: "route discovery performance no presets", page: 1, coverageFixture: "performance-no-presets", languageIndex, fontIndex },
    { name: "route discovery graphics conditional actions", page: 5, coverageFixture: "graphics-actions", languageIndex, fontIndex },
    { name: "route discovery graphics absent NVIDIA blacklist", page: 5, coverageFixture: "graphics-no-nvidia-blacklisted", languageIndex, fontIndex },
    { name: "route discovery graphics no iGPU active", page: 5, coverageFixture: "graphics-no-igpu-active", languageIndex, fontIndex },
    { name: "route discovery settings conditional actions", page: 3, coverageFixture: "settings-actions", languageIndex, fontIndex },
    { name: "route discovery settings tray without GNOME", page: 3, coverageFixture: "settings-tray-unavailable-no-gnome", languageIndex, fontIndex },
  );
  for (const [kind, variants] of Object.entries({
    conflict: ["default"],
    clamp: ["default"],
    // Busy/running-only variants have no enabled route of their own; their
    // disabled semantics stay in the modal/input-gate and responsive suites.
    preset_leave: ["save", "apply", "both"],
    update: ["default"],
    installer: ["success", "warning-reboot", "reboot"],
  })) {
    for (const variant of variants) {
      surfaces.push({
        name: `route discovery ${kind}:${variant}`,
        page: ["conflict", "clamp", "preset_leave"].includes(kind) ? 1 : 3,
        modal: [kind, variant],
        languageIndex,
        fontIndex,
      });
    }
  }
  for (const variant of ["empty", "incomplete", "populated", "loading", "action_running"]) {
    for (const tab of [0, 1]) {
      const modes = variant !== "populated"
        ? [0]
        : tab === 0
          ? [0, 1, 2, 3, 4]
          : [0, 5, 6];
      for (const mode of modes) {
        surfaces.push({
          name: `route discovery dGPU:${variant}:tab${tab}:mode${mode}`,
          page: 5,
          dgpu: { variant, tab, mode },
          languageIndex,
          fontIndex,
        });
      }
    }
  }
  invariant(startIndex >= 0 && startIndex < surfaces.length,
    `route start ${startIndex + 1} is outside 1..${surfaces.length}`);
  const exclusiveEnd = endIndex === undefined || endIndex === null
    ? surfaces.length
    : endIndex;
  invariant(exclusiveEnd > startIndex && exclusiveEnd <= surfaces.length,
    `route end ${exclusiveEnd} is outside ${startIndex + 1}..${surfaces.length}`);
  const selectedSurfaces = surfaces.slice(startIndex, exclusiveEnd);
  let actions = 0;
  for (const [offset, surface] of selectedSurfaces.entries()) {
    const index = startIndex + offset;
    console.log(`Route discovery ${index + 1}/${surfaces.length}: ${surface.name}`);
    const callbacksBefore = new Set(ACTUAL_CALLBACK_COVERAGE);
    const surfaceActions = await exploreAccessibleSurface(bidi, context, surface);
    actions += surfaceActions;
    const newCallbacks = [...ACTUAL_CALLBACK_COVERAGE]
      .filter((callback) => !callbacksBefore.has(callback)).sort();
    console.log(`Route discovery ${index + 1}/${surfaces.length}: PASS (${surfaceActions} real actions; callbacks ${newCallbacks.join(", ") || "none"})`);
  }
  return { surfaces: selectedSurfaces.length, actions };
}

function assertGenericPageProbe(state, label) {
  const pageName = PAGE_CASES.find(([page]) => page === state?.page)?.[1];
  invariant(pageName, `${label}: action state has an unknown page ${state?.page}`);
  const probe = state.pages?.[pageName];
  invariant(probe && typeof probe === "object", `${label}: missing ${pageName} page layout probe`);
  invariant(probe.layout_ok === true && probe.horizontal_overflow === false,
    `${label}: ${pageName} page layout failed: ${JSON.stringify(probe)}`);
  return pageName;
}

function visibleDialogProbeNames(actionState, fixture = null) {
  // The fixture declaration is authoritative for synthetic dialog setup.
  // Several production visibility properties intentionally expose a
  // user-facing name (`conflict_visible`) rather than the internal fixture
  // key, and installer/clamp visibility is not mirrored in state at all.
  if (fixture?.modal) return [fixture.modal[0]];
  if (fixture?.dgpu) return ["dgpu"];
  const names = [];
  if (actionState.dialogs?.conflict_visible === true) names.push("conflict");
  if (actionState.dialogs?.preset_leave_visible === true) names.push("preset_leave");
  if (actionState.dialogs?.update_visible === true) names.push("update");
  if (actionState.dgpu_dialog?.visible === true) names.push("dgpu");
  return names;
}

function assertDialogProbes(state, testCase, visibleDialogs) {
  invariant(state.dialogs_layout && typeof state.dialogs_layout === "object",
    `${testCase.id}: semantic state omitted detailed dialog layout probes`);
  for (const probeName of visibleDialogs) {
    const probe = state.dialogs_layout[probeName];
    invariant(probe && typeof probe === "object",
      `${testCase.id}: missing ${probeName} dialog layout probe`);
    for (const field of ["layout_ok", "action_layout_ok", "action_labels_fit", "text_layout_ok"]) {
      invariant(probe[field] === true,
        `${testCase.id}: ${probeName}.${field} failed: ${JSON.stringify(probe)}`);
    }
    if (probeName === "dgpu") {
      invariant(probe.tabs_layout_ok === true,
        `${testCase.id}: dGPU dialog tabs layout failed: ${JSON.stringify(probe)}`);
    }
    invariant(Number.isFinite(probe.frame?.width) && probe.frame.width > 0
        && Number.isFinite(probe.frame?.height) && probe.frame.height > 0,
      `${testCase.id}: ${probeName} dialog frame has invalid geometry: ${JSON.stringify(probe)}`);
  }
}

async function resetScenarioFixtures(bidi, context) {
  // The deterministic default is Custom: dashboard therefore exposes platform
  // profile, active-preset, and GPU-mode selectors. That catches the exact
  // leaked low-power profile which otherwise removes Performance fan controls.
  const reset = await evaluateJson(bidi, context,
    `window.legionixAudit?.resetFixture?.() ?? false`);
  invariant(reset === true,
    "preview omitted or rejected resetFixture(); independent semantic surfaces cannot share fixture state");
  const snapshot = await waitForAuditState(bidi, context,
    `state.page === 0
      && state.language_index === 0
      && state.font_index === 2
      && Math.abs(state.text_scale - ${FONT_SCALES[2]}) < 0.001
      && state.profile === "custom"
      && state.profile_index === 3
      && controls.some((control) => control.accessible_id === "global-profile-selector"
        && control.role === "combobox" && control.value === "Користувацький")
      && state.settings?.active_tab === 0
      && state.dgpu_dialog?.visible === false
      && state.dialogs?.preset_leave_visible !== true
      && state.dialogs?.conflict_visible !== true
      && state.dialogs?.update_visible !== true
      && !controls.some((control) => control.role === "groupbox")
      && (${pageSemanticTreePredicate(0)})`, bidi.timeoutMs);
  invariant(!snapshot.timeout,
    `resetFixture() did not restore the deterministic semantic baseline: ${JSON.stringify(snapshot)}`);
  return snapshot;
}

function insideFrame(control, frame) {
  return control.geometry.x >= frame.geometry.x - 0.5
    && control.geometry.y >= frame.geometry.y - 0.5
    && control.geometry.x + control.geometry.width
      <= frame.geometry.x + frame.geometry.width + 0.5
    && control.geometry.y + control.geometry.height
      <= frame.geometry.y + frame.geometry.height + 0.5;
}

function assertActiveOverlaySemantics(baseline, controls, fixture) {
  // Some modal fixtures intentionally materialize dirty-state actions in the
  // obscured page (for example Performance's Save button). They are not modal
  // controls merely because they were absent in the clean baseline. The modal
  // contract is instead: exactly one active frame, no enabled actionable item
  // outside it, and enabled modal actions wholly inside it.
  void baseline;
  const frames = controls.filter((control) => control.role === "groupbox"
    && ["dialog-shell", "dgpu-consumers-dialog"].includes(control.accessible_id));
  invariant(frames.length === 1,
    `${fixture.id}: active overlay exposes no semantic groupbox frame`);
  const frame = frames[0];
  const actionableOutside = controls.filter((control) => !insideFrame(control, frame)
    && control.enabled && supportedAccessibleActions(control).length > 0);
  invariant(actionableOutside.length === 0,
    `${fixture.id}: enabled controls remain actionable outside the modal frame: ${actionableOutside.slice(0, 5).map((control) => `${control.role}:${control.label}`).join(", ")}`);

  const modalSemanticControls = controls.filter((control) => insideFrame(control, frame)
    && advertisedAccessibleActions(control).length > 0);
  const modalActions = modalSemanticControls.filter((control) => control.enabled);
  if (fixture.inertActions === true) {
    // A pending external preset operation deliberately keeps the dialog open
    // while every action is inert. Assert that this remains a semantic modal
    // with only disabled controls instead of requiring an enabled action that
    // production must not expose in its busy state.
    invariant(modalSemanticControls.length > 0
        && modalActions.length === 0
        && modalSemanticControls.every((control) => control.enabled === false),
    `${fixture.id}: busy overlay exposed an enabled or missing semantic action`);
  } else {
    invariant(modalActions.length > 0,
      `${fixture.id}: active overlay exposes no independently owned actionable semantic controls`);
  }
  for (const control of modalActions) {
    invariant(insideFrame(control, frame),
      `${fixture.id}: modal control ${control.role} ${JSON.stringify(control.label)} escapes its frame`);
  }
  // Geometry alone cannot distinguish the modal subtree from a disabled
  // underlying control projected beneath it: both live in the flat Firefox
  // accessibility inventory. A background control is independently proved
  // inert above; here only simultaneously active modal hit targets can form
  // a real overlap. Dialog probes retain the all-actions layout contract for
  // disabled/busy modal variants.
  assertActionControlsDoNotOverlap(modalActions, `${fixture.id}: modal actions`);
  return frame;
}

async function runResponsiveScenarioCases(bidi, context, timeoutMs) {
  const fixtures = [
    { id: "conflict:default", page: 1, modal: ["conflict", "default"] },
    { id: "clamp:default", page: 1, modal: ["clamp", "default"] },
    { id: "preset_leave:save", page: 1, modal: ["preset_leave", "save"] },
    { id: "preset_leave:apply", page: 1, modal: ["preset_leave", "apply"] },
    { id: "preset_leave:both", page: 1, modal: ["preset_leave", "both"] },
    { id: "preset_leave:busy", page: 1, modal: ["preset_leave", "busy"], inertActions: true },
    { id: "update:default", page: 3, modal: ["update", "default"] },
    ...["running", "success", "warning", "warning-reboot", "failure", "reboot"].map((variant) => ({
      id: `installer:${variant}`, page: 3, modal: ["installer", variant],
    })),
    ...["empty", "incomplete", "populated", "loading", "action_running"].flatMap((variant) =>
      [0, 1].map((tab) => ({
        id: `dgpu:${variant}:tab${tab}`, page: 5, dgpu: { variant, tab, mode: 0 },
      }))),
    ...[1, 2, 3, 4].map((mode) => ({
      id: `dgpu:populated:tab0:mode${mode}`,
      page: 5,
      dgpu: { variant: "populated", tab: 0, mode },
    })),
    ...[5, 6].map((mode) => ({
      id: `dgpu:populated:tab1:mode${mode}`,
      page: 5,
      dgpu: { variant: "populated", tab: 1, mode },
    })),
  ];
  const fontIndices = [2, FONT_SCALES.length - 1];
  const backgroundGateVerified = new Set();
  let count = 0;

  for (const [width, height] of VIEWPORTS) {
    for (const dpr of DEVICE_PIXEL_RATIOS) {
      await setLogicalViewport(bidi, context, width, height, dpr);
      const viewportSnapshot = await waitForAuditState(bidi, context,
        viewportPredicate(width, height, dpr), timeoutMs);
      invariant(!viewportSnapshot.timeout,
        `responsive canvas/Slint viewport did not settle at ${width}x${height} DPR ${dpr}: ${JSON.stringify(viewportSnapshot)}`);
      for (const languageIndex of LANGUAGE_INDICES) {
        for (const fontIndex of fontIndices) {
          for (const fixture of fixtures) {
          const resetSnapshot = await resetScenarioFixtures(bidi, context);
          const changed = await evaluateJson(bidi, context,
            `window.legionixAudit.setState(${fixture.page}, ${languageIndex}, ${fontIndex})`);
          invariant(changed === true,
            `${fixture.id}: could not set responsive locale/text-scale fixture`);
          const baselineSnapshot = await waitForPageSemanticTree(
            bidi, context, fixture.page, languageIndex, fontIndex,
            `${fixture.id} underlying page`, timeoutMs,
            isResetBaselineState(fixture.page, languageIndex, fontIndex)
              ? null
              : resetSnapshot.semantic_tree_fingerprint,
          );
          const baseline = assertControlInventory(baselineSnapshot.inventory, `${fixture.id} underlying page`);
          if (fixture.modal) {
            const setup = await auditAction(bidi, context, "set_modal_fixture", {
              text: fixture.modal[0], secondaryText: fixture.modal[1],
            });
            invariant(setup?.ok === true, `${fixture.id}: modal fixture failed`);
          } else {
            const setup = await auditAction(bidi, context, "set_dgpu_fixture", {
              text: fixture.dgpu.variant,
            });
            invariant(setup?.ok === true, `${fixture.id}: dGPU fixture failed`);
            invariant(await evaluateJson(bidi, context,
              `window.legionixAudit.setDgpuDialog(true, ${fixture.dgpu.tab})`) === true,
            `${fixture.id}: dGPU tab fixture failed`);
            invariant(await evaluateJson(bidi, context,
              `window.legionixAudit.setDgpuDialogMode(${fixture.dgpu.mode})`) === true,
            `${fixture.id}: dGPU disclosure fixture failed`);
          }
          const configured = await evaluateJson(bidi, context, `window.legionixAudit.state()`);
          const visibleDialogs = visibleDialogProbeNames(configured, fixture);
          const detailedDialogPredicate = visibleDialogs.map((name) => {
            const key = JSON.stringify(name);
            return `state.dialogs_layout?.[${key}]?.layout_ok === true
              && state.dialogs_layout?.[${key}]?.action_layout_ok === true
              && state.dialogs_layout?.[${key}]?.action_labels_fit === true
              && state.dialogs_layout?.[${key}]?.text_layout_ok === true
              && state.dialogs_layout?.[${key}]?.frame?.width > 0
              && state.dialogs_layout?.[${key}]?.frame?.height > 0
              ${name === "dgpu" ? `&& state.dialogs_layout?.[${key}]?.tabs_layout_ok === true` : ""}`;
          }).join(" && ") || "true";

          const snapshot = await waitForAuditState(bidi, context,
            `(${viewportPredicate(width, height, dpr)})
              && state.pages?.[state.page_name]?.layout_ok === true
              && state.pages?.[state.page_name]?.horizontal_overflow === false
              && state.dialogs?.layout_ok === true
              && controls.some((control) => control.role === "groupbox"
                && (control.accessible_id === "dialog-shell"
                  || control.accessible_id === "dgpu-consumers-dialog"))
              && (${detailedDialogPredicate})`, timeoutMs,
          baselineSnapshot.semantic_tree_fingerprint);
          invariant(!snapshot.timeout,
            `${fixture.id}: responsive layout was not acknowledged at ${width}x${height}, DPR ${dpr}, locale ${languageIndex}, scale ${FONT_SCALES[fontIndex]}: ${JSON.stringify(snapshot)}`);
          assertGenericPageProbe(snapshot.state, fixture.id);
          invariant(snapshot.state.dialogs.layout_ok === true,
            `${fixture.id}: dialog layout contract failed`);
          assertDialogProbes(snapshot.state, fixture, visibleDialogs);
          const overlayControls = assertControlInventory(snapshot.inventory, `${fixture.id} active overlay`);
          const overlayFrame = assertActiveOverlaySemantics(baseline, overlayControls, fixture);
          assertViewportContainment(
            overlayFrame,
            snapshot.state.viewport.width,
            snapshot.state.viewport.height,
            `${fixture.id} responsive dialog frame`,
          );
          if (!backgroundGateVerified.has(fixture.id)) {
            await assertBackgroundBridgeBlocked(
              bidi, context, baseline, overlayControls, fixture,
            );
            backgroundGateVerified.add(fixture.id);
          }
          count += 1;
          }
        }
      }
    }
  }
  invariant(backgroundGateVerified.size === fixtures.length,
    `modal background gate coverage mismatch: ${backgroundGateVerified.size}/${fixtures.length}`);
  await resetScenarioFixtures(bidi, context);
  return count;
}

async function terminateOwnedProcessGroup(child) {
  if (!child || child.exitCode !== null || !child.pid) return;
  try {
    process.kill(-child.pid, "SIGTERM");
  } catch (error) {
    if (error.code !== "ESRCH") throw error;
  }
  await Promise.race([
    new Promise((resolve) => child.once("exit", resolve)),
    new Promise((resolve) => setTimeout(resolve, 2_000)),
  ]);
  if (child.exitCode === null) {
    try {
      process.kill(-child.pid, "SIGKILL");
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  }
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  if (options.help) {
    usage();
    return;
  }

  const port = await freePort();
  const profile = await mkdtemp(path.join(tmpdir(), "legionix-ui-audit-"));
  const firefoxArgs = [
    "--no-remote",
    "--profile", profile,
    "--remote-debugging-port", String(port),
  ];
  if (options.headless) firefoxArgs.unshift("--headless");
  const browser = spawn(options.firefox, firefoxArgs, {
    detached: true,
    stdio: ["ignore", "pipe", "pipe"],
  });
  const stdout = boundedLog(browser.stdout);
  const stderr = boundedLog(browser.stderr);
  const browserLog = () => `${stdout()}${stderr()}`;
  let browserSpawnError = null;
  browser.on("error", (error) => { browserSpawnError = error; });
  let bidi = null;
  let sessionStarted = false;
  let cleanupPromise = null;
  const cleanup = () => {
    cleanupPromise ??= (async () => {
      if (sessionStarted) {
        await bidi.command("session.end").catch((error) =>
          console.error(`warning: Firefox BiDi session cleanup failed: ${error.message}`));
      }
      bidi?.close();
      await terminateOwnedProcessGroup(browser);
      await rm(profile, { recursive: true, force: true });
    })();
    return cleanupPromise;
  };
  const interrupt = (exitCode) => {
    cleanup().finally(() => process.exit(exitCode));
  };
  const onSigint = () => interrupt(130);
  const onSigterm = () => interrupt(143);
  process.once("SIGINT", onSigint);
  process.once("SIGTERM", onSigterm);

  try {
    await waitForFirefox(port, browser, options.timeoutMs, browserLog, () => browserSpawnError);
    bidi = new BidiConnection(`ws://127.0.0.1:${port}/session`, options.timeoutMs);
    await bidi.connect();
    await bidi.command("session.new", {
      capabilities: {
        alwaysMatch: {
          browserName: "firefox",
          acceptInsecureCerts: true,
        },
      },
    });
    sessionStarted = true;
    const created = await bidi.command("browsingContext.create", { type: "tab" });
    const context = created.context;
    await bidi.command("browsingContext.navigate", {
      context,
      url: options.url,
      wait: "complete",
    });

    const ready = await evaluateJson(bidi, context,
      `window.legionixAudit?.waitReady?.(${options.timeoutMs}) ?? null`);
    invariant(ready?.ready === true, `preview semantic API did not become ready: ${JSON.stringify(ready)}`);
    await resetScenarioFixtures(bidi, context);
    await waitForPageSemanticTree(
      bidi, context, 0, 0, 2, "initial full preview fixture", options.timeoutMs,
    );
    const [rawCases, advertisedActions] = await Promise.all([
      evaluateJson(bidi, context, `window.legionixAudit?.cases?.() ?? null`),
      evaluateJson(bidi, context, `window.legionixAudit?.actions?.() ?? null`),
    ]);
    const cases = normalizeManifest(rawCases);
    const schema = validateCases(cases, advertisedActions);
    const directCallbacks = new Set(cases
      .filter((testCase) => testCase.coverage.includes("callback"))
      .map((testCase) => testCase.action)
      .filter((callback) => !INTERNAL_CALLBACKS.has(callback)));
    invariant(directCallbacks.size === 71,
      `expected 71 direct user-facing callback routes, found ${directCallbacks.size}`);

    if (options.routeOnly) {
      console.log("Route-only diagnostic: skipping acceptance and layout matrices");
      const routeDiscovery = await runDirectRouteDiscovery(
        bidi, context, 1, 1, options.routeStart - 1, options.routeEnd,
      );
      const covered = [...directCallbacks]
        .filter((callback) => ACTUAL_CALLBACK_COVERAGE.has(callback)).sort();
      const missing = [...directCallbacks]
        .filter((callback) => !ACTUAL_CALLBACK_COVERAGE.has(callback)).sort();
      console.log(`Route-only coverage: ${covered.length}/${directCallbacks.size}; ${routeDiscovery.actions} actions across ${routeDiscovery.surfaces} surfaces`);
      console.log(`Route-only missing: ${missing.join(", ") || "none"}`);
      return;
    }

    if (options.callbacksOnly) {
      console.log("Callback-contract diagnostic: skipping layout matrices");
      await auditControlBridge(bidi, context);
      const directRouteAcceptance = await runDirectCallbackAcceptance(
        bidi, context, directCallbacks, options.callbackName,
      );
      const missing = [...directCallbacks]
        .filter((callback) => !ACTUAL_CALLBACK_COVERAGE.has(callback)).sort();
      invariant(options.callbackName !== null || missing.length === 0,
        `direct callback contract left routes uncovered: ${missing.join(", ")}`);
      console.log(`Callback-contract coverage: ${directRouteAcceptance.cases}/${directCallbacks.size}`);
      return;
    }

    if (options.supplementalOnly) {
      console.log("Supplemental browser interaction diagnostic: constrained popups/capability states");
      await auditControlBridge(bidi, context);
      const popoverActions = await runConstrainedPopoverAcceptance(bidi, context);
      const localActions = await runLocalControlJourneyAcceptance(bidi, context);
      const capabilityStates = await runCapabilityAndCardinalityAcceptance(bidi, context);
      const startupStates = await runStartupHardwareSyncAcceptance(bidi, context);
      const conditional = await runConditionalRouteAcceptance(bidi, context);
      console.log(`Supplemental constrained popovers: PASS (${popoverActions} real semantic actions)`);
      console.log(`Supplemental local/modal/dynamic controls: PASS (${localActions} real semantic actions)`);
      console.log(`Supplemental hardware/capability states: PASS (${capabilityStates} responsive states)`);
      console.log(`Supplemental startup reconciliation: PASS (${startupStates} overlay states)`);
      console.log(`Supplemental conditional branches: PASS (${conditional.actions} real semantic actions; ${conditional.states} guarded states)`);
      return;
    }

    if (options.capabilityOnly) {
      console.log("Capability/browser-scroll diagnostic: skipping callback and layout matrices");
      await auditControlBridge(bidi, context);
      const capabilityStates = await runCapabilityAndCardinalityAcceptance(bidi, context);
      console.log(`Capability/browser-scroll states: PASS (${capabilityStates})`);
      return;
    }

    if (options.responsiveOnly) {
      console.log("Responsive fixture diagnostic: skipping callback and page layout matrices");
      await auditControlBridge(bidi, context);
      const responsiveScenarioCount = await runResponsiveScenarioCases(
        bidi, context, options.timeoutMs,
      );
      console.log(`Responsive modal/dGPU states: PASS (${responsiveScenarioCount})`);
      return;
    }

    // `action()` is used below only to reach deterministic fixture states. All
    // acceptance actions go through activateControl() and the production
    // Slint item's accessibility action.
    console.log(`Fixture schema only: ${schema.ids} cases name ${schema.actions} synthetic setup actions (zero interaction credit)`);
    const controlBridge = await auditControlBridge(bidi, context);
    console.log(`Production control bridge: PASS (${controlBridge.controls} semantic controls)`);
    const accessible = await runAccessibleControlAcceptance(bidi, context);
    console.log(`Accessible production controls: PASS (${accessible.realActions} real actions across ${accessible.inventoryStates} page states)`);
    const modalInputGateCases = await runModalInputGateRegressions(bidi, context);
    console.log(`Modal input-gate regressions: PASS (${modalInputGateCases} semantic scenarios)`);
    const toastActions = await runToastAcceptance(bidi, context);
    console.log(`Toast actions: PASS (${toastActions} real semantic routes)`);
    const startupStates = await runStartupHardwareSyncAcceptance(bidi, context);
    console.log(`Startup reconciliation overlay: PASS (${startupStates} browser states)`);
    const navigationActions = await runNavigationAcceptance(bidi, context);
    console.log(`Navigation actions: PASS (${navigationActions} real semantic routes)`);
    const directRouteAcceptance = await runDirectCallbackAcceptance(
      bidi, context, directCallbacks,
    );
    console.log(`Direct callback contract: PASS (${directRouteAcceptance.cases}/71 real semantic journeys)`);
    const localActions = await runLocalControlJourneyAcceptance(bidi, context);
    console.log(`Local/modal/dynamic controls: PASS (${localActions} real semantic actions)`);
    const constrainedPopoverActions = await runConstrainedPopoverAcceptance(bidi, context);
    console.log(`Constrained popup interactions: PASS (${constrainedPopoverActions} real semantic actions)`);
    const capabilityStates = await runCapabilityAndCardinalityAcceptance(bidi, context);
    console.log(`Hardware/capability states: PASS (${capabilityStates} responsive states)`);
    const conditional = await runConditionalRouteAcceptance(bidi, context);
    console.log(`Conditional branches: PASS (${conditional.actions} real semantic actions; ${conditional.states} guarded states)`);
    for (const action of ["default", "expand", "set_value", "increment", "decrement"]) {
      invariant([...ACTUAL_CONTROL_KINDS].some((kind) => kind.endsWith(`:${action}`)),
        `no production control exercised the supported ${action} accessibility action`);
    }
    const coveredDirectRoutes = [...directCallbacks]
      .filter((callback) => ACTUAL_CALLBACK_COVERAGE.has(callback));
    const missingDirectRoutes = [...directCallbacks]
      .filter((callback) => !ACTUAL_CALLBACK_COVERAGE.has(callback)).sort();
    console.log(`Actual callback coverage: ${coveredDirectRoutes.length}/${directCallbacks.size} direct routes from ${directRouteAcceptance.actions} named real-control journeys`);
    if (missingDirectRoutes.length > 0) {
      console.log(`Unexposed direct routes: ${missingDirectRoutes.join(", ")}`);
    }
    invariant(missingDirectRoutes.length === 0,
      `direct routes lack an actual accessible control path: ${missingDirectRoutes.join(", ")}`);
    const matrixCount = await runLayoutMatrix(bidi, context, options.timeoutMs);
    console.log(`Page/locale/scale/size states: PASS (${matrixCount})`);
    const responsiveScenarioCount = await runResponsiveScenarioCases(
      bidi, context, options.timeoutMs,
    );
    console.log(`Responsive modal/dGPU states: PASS (${responsiveScenarioCount})`);
    console.log(`PASS: ${accessible.realActions + toastActions + navigationActions + directRouteAcceptance.actions + localActions + constrainedPopoverActions + conditional.actions} real accessible control actions; ${modalInputGateCases} modal input-gate scenarios; ${matrixCount} page/locale/scale/size states; ${responsiveScenarioCount} responsive modal/dGPU fixture states; ${capabilityStates} hardware/capability states; ${startupStates} startup overlay states; ${conditional.states} conditional guarded states; ${controlBridge.controls} initial production controls`);
    console.log(`Actual accessible roles/actions: ${[...ACTUAL_CONTROL_KINDS].sort().join(", ")}`);
  } finally {
    process.off("SIGINT", onSigint);
    process.off("SIGTERM", onSigterm);
    await cleanup();
  }
}

main().catch((error) => {
  console.error(`FAIL: ${error.message}`);
  process.exitCode = 1;
});
