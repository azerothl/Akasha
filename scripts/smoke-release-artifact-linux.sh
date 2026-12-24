#!/usr/bin/env bash
# First-boot smoke for a published Linux x86_64 CPU release zip (issue #141).
# Downloads (or uses a local zip), extracts to a clean dir, temp HOME, init, daemon, doctor, one embedded reply.
#
# Usage:
#   bash scripts/smoke-release-artifact-linux.sh
#   RELEASE_TAG=v0.11.0 bash scripts/smoke-release-artifact-linux.sh
#   ARTIFACT_ZIP=/path/to/akasha-linux-x86_64.zip bash scripts/smoke-release-artifact-linux.sh
#   SKIP_INFERENCE=1 bash scripts/smoke-release-artifact-linux.sh   # HTTP + doctor only (faster)
#
# Env:
#   AKASHA_REPO     GitHub repo (default: azerothl/Akasha)
#   RELEASE_TAG     Release tag to download (default: v0.11.0)
#   ARTIFACT_NAME   Zip name (default: akasha-linux-x86_64.zip)
#   EXPECTED_VERSION Optional package version check (accepts 0.12.0 or v0.12.0)
#   INFERENCE_TIMEOUT_SECS  Max wait for first embedded reply (default: 240)
set -euo pipefail

AKASHA_REPO="${AKASHA_REPO:-azerothl/Akasha}"
RELEASE_TAG="${RELEASE_TAG:-v0.11.0}"
ARTIFACT_NAME="${ARTIFACT_NAME:-akasha-linux-x86_64.zip}"
INFERENCE_TIMEOUT_SECS="${INFERENCE_TIMEOUT_SECS:-240}"
SKIP_INFERENCE="${SKIP_INFERENCE:-0}"
EXPECTED_VERSION="${EXPECTED_VERSION:-}"
EXPECTED_VERSION="${EXPECTED_VERSION#v}"

WORK="$(mktemp -d)"
FAKE_HOME="$(mktemp -d)"
EXTRACT="$WORK/extract"
LOG="$WORK/smoke.log"
PORT="$(python3 -c "import socket; s=socket.socket(); s.bind(('127.0.0.1',0)); print(s.getsockname()[1]); s.close()")"

cleanup() {
  if [[ -n "${SMOKE_EVIDENCE_DIR:-}" ]]; then
    mkdir -p "$SMOKE_EVIDENCE_DIR"
    for evidence in "$LOG" "$WORK/task.json" "$WORK/doctor.log" "$WORK/embedded-hardware.json" "$WORK/embedded-status.json" "$WORK/embedded-status-after.json" "$WORK/ui.log" "$WORK/ui.log.wm" "$WORK/xvfb.log" "$WORK/ui-screenshot.png" "$WORK/ui-screen.txt" "$HOME/akasha/llm_router.yaml"; do
      [[ ! -f "$evidence" ]] || cp -- "$evidence" "$SMOKE_EVIDENCE_DIR/"
    done
  fi
  if [[ -n "${UIPID:-}" ]]; then
    kill "$UIPID" 2>/dev/null || true
    wait "$UIPID" 2>/dev/null || true
  fi
  if [[ -n "${DPID:-}" ]]; then
    kill "$DPID" 2>/dev/null || true
    wait "$DPID" 2>/dev/null || true
  fi
  rm -rf "$WORK" "$FAKE_HOME"
}
trap cleanup EXIT

log() { echo "[smoke-release-artifact] $*" | tee -a "$LOG"; }

if [[ -n "${ARTIFACT_ZIP:-}" ]]; then
  ZIP="$ARTIFACT_ZIP"
  [[ -f "$ZIP" ]] || { log "::error::ARTIFACT_ZIP not found: $ZIP"; exit 1; }
else
  ZIP="$WORK/$ARTIFACT_NAME"
  log "Downloading $AKASHA_REPO $RELEASE_TAG $ARTIFACT_NAME"
  gh release download "$RELEASE_TAG" --repo "$AKASHA_REPO" --pattern "$ARTIFACT_NAME" --dir "$WORK"
fi

mkdir -p "$EXTRACT"
unzip -q "$ZIP" -d "$EXTRACT"
# Zip may flatten at root or one subfolder
if [[ -f "$EXTRACT/akasha" ]]; then
  ROOT="$EXTRACT"
elif [[ -d "$EXTRACT/akasha-linux-x86_64" && -f "$EXTRACT/akasha-linux-x86_64/akasha" ]]; then
  ROOT="$EXTRACT/akasha-linux-x86_64"
else
  ROOT="$(find "$EXTRACT" -maxdepth 2 -name akasha -type f | head -1 | xargs dirname)"
fi
[[ -f "$ROOT/akasha" && -f "$ROOT/akasha-daemon" ]] || {
  log "::error::akasha binaries not found under $EXTRACT"
  exit 1
}
for required_spec in 09_event_model.yaml 10_data_model.yaml; do
  if [[ ! -f "$ROOT/spec/$required_spec" ]]; then
    log "::error::release artifact is missing spec/$required_spec"
    exit 1
  fi
done

chmod +x "$ROOT/akasha" "$ROOT/akasha-daemon" "$ROOT/akasha-tui"
[[ -d "$ROOT/scripts" ]] && chmod +x "$ROOT/scripts/"*.sh 2>/dev/null || true

export HOME="$FAKE_HOME"
unset AKASHA_DATA_DIR AKASHA_SPEC_DIR || true
export AKASHA_PORT="$PORT"
export AKASHA_LANG="en"
export AKASHA_EMBEDDED_BACKEND="candle"
export OLLAMA_HOST="http://127.0.0.1:1"
cd "$ROOT"

log "HOME=$HOME AKASHA_PORT=$PORT extract=$ROOT"

INIT_START=$(date +%s)
VERSION_OUTPUT=$(./akasha --version | tee -a "$LOG")
if [[ -n "$EXPECTED_VERSION" && "$VERSION_OUTPUT" != *"$EXPECTED_VERSION"* ]]; then
  log "::error::expected package version $EXPECTED_VERSION; got $VERSION_OUTPUT"
  exit 1
fi
./akasha init --defaults 2>&1 | tee -a "$LOG"
INIT_END=$(date +%s)
log "init_duration_s=$((INIT_END - INIT_START))"

[[ -f "$HOME/akasha/llm_router.yaml" ]] || {
  log "::error::data dir missing after init"
  exit 1
}
if ! grep -Eq '^[[:space:]]*provider:[[:space:]]*akasha_embedded[[:space:]]*$' "$HOME/akasha/llm_router.yaml"; then
  log "::error::first-run configuration does not route to akasha_embedded"
  exit 1
fi
log "embedded_primary_route=passed"

# Candle's small first-run model can echo the default tool catalog into a
# deterministic health reply. Keep this smoke focused on inference only.
cat >"$HOME/akasha/tools_policy.yaml" <<'POLICY'
default_profile: release_smoke_no_tools
tool_profiles:
  release_smoke_no_tools: []
allowed_read_paths: []
allowed_write_paths: []
allowed_commands: []
web_search_enabled: false
web_crawl_enabled: false
browser_enabled: false
POLICY
log "smoke_tool_policy=restricted"
# Explicit greedy sampling in the isolated qualification profile only.
printf '%s\n' '{"temperature":0.0}' > "$HOME/akasha/agent_profile.json"
log "smoke_profile=temperature_zero_requested"

DAEMON_START=$(date +%s)
env -u GH_TOKEN -u GITHUB_TOKEN ./akasha-daemon >>"$LOG" 2>&1 &
DPID=$!
BASE="http://127.0.0.1:${PORT}"

ok=0
for _ in $(seq 1 90); do
  if curl -sf "${BASE}/api/status" >/dev/null 2>&1; then
    ok=1
    break
  fi
  sleep 1
done
DAEMON_END=$(date +%s)
if [[ "$ok" != 1 ]]; then
  log "::error::daemon did not become healthy within 90s"
  tail -40 "$LOG" || true
  exit 1
fi
log "daemon_ready_duration_s=$((DAEMON_END - DAEMON_START))"

DOCTOR_OK=1
if ./akasha doctor 2>&1 | tee "$WORK/doctor.log" | tee -a "$LOG"; then
  if grep -Fq 'All checks passed.' "$WORK/doctor.log"; then
    log "doctor_ok=true"
  else
    DOCTOR_OK=0
    log "::error::doctor exited successfully but did not report all checks passed"
  fi
else
  DOCTOR_OK=0
  log "::error::doctor failed; diagnostics retained"
fi

curl -sf "${BASE}/" | grep -q '"status":"ok"' || { log "::error::GET /"; exit 1; }
curl -sf "${BASE}/api/status" | grep -q '"status":"ok"' || { log "::error::GET /api/status"; exit 1; }

# Reach the calibration candidate loader before inference. A healthy daemon
# can still expose zero candidates if its packaged profile is missing.
curl -sf --max-time 10 "${BASE}/api/router/embedded/hardware" > "$WORK/embedded-hardware.json" \
  && python3 -c 'import json,sys; d=json.load(sys.stdin); assert d.get("static_candidates"), "no embedded calibration candidates"' < "$WORK/embedded-hardware.json" \
  || { log "::error::Embedded calibration profiles did not load from the extracted archive"; exit 1; }
log "embedded_calibration_profiles=passed"

EMBED_STATUS=$(curl -sf "${BASE}/api/router/embedded-status")
echo "$EMBED_STATUS" | tee "$WORK/embedded-status.json" | tee -a "$LOG"
echo "$EMBED_STATUS" | python3 -c "import json,sys; d=json.load(sys.stdin); assert d.get('embedded_available') is True, d" \
  || { log "::error::embedded not available"; exit 1; }

if [[ "$SKIP_INFERENCE" == 1 ]]; then
  if [[ "$DOCTOR_OK" != 1 ]]; then
    exit 1
  fi
  log "SKIP_INFERENCE=1 — smoke OK (no LLM call)"
  exit 0
fi

smoke_desktop_ui() {
  case "$(uname -s)" in
    Linux)
      local appdir="$ROOT/ui/appimage/Akasha.AppDir"
      local app="$appdir/AppRun"
      [[ -x "$app" ]] || { log "::error::Linux desktop UI AppRun is missing or not executable in the full archive"; return 1; }
      [[ -x "$appdir/AppRun.wrapped" ]] || { log "::error::Linux desktop UI AppRun.wrapped is missing or not executable in the full archive"; return 1; }
      [[ -x "$appdir/usr/bin/akasha-ui" ]] || { log "::error::Linux desktop UI binary is missing or not executable in the full archive"; return 1; }
      command -v xvfb-run >/dev/null || { log "::error::xvfb-run is required for the Linux desktop UI smoke"; return 1; }
      command -v xdotool >/dev/null || { log "::error::xdotool is required for the Linux desktop UI smoke"; return 1; }
      command -v openbox >/dev/null || { log "::error::openbox is required for the Linux desktop UI smoke"; return 1; }
      command -v scrot >/dev/null || { log "::error::scrot is required for the Linux desktop UI smoke"; return 1; }
      command -v tesseract >/dev/null || { log "::error::tesseract is required for the Linux desktop UI smoke"; return 1; }
      if ! xvfb-run -a -e "$WORK/xvfb.log" bash -c '
        set -euo pipefail
        app="$1"
        log_file="$2"
        screenshot="$3"
        screen_text_file="$4"
        find_akasha_window() {
          while IFS= read -r window; do
            local title class window_pid
            title="$(xdotool getwindowname "$window" 2>/dev/null || true)"
            class="$(xdotool getwindowclassname "$window" 2>/dev/null || true)"
            window_pid="$(xdotool getwindowpid "$window" 2>/dev/null || true)"
            if [[ "${title,,} ${class,,}" == *akasha* || "$window_pid" == "${pid:-}" ]]; then
              printf "%s|%s|%s|%s\n" "$window" "$window_pid" "$title" "$class"
              return 0
            fi
          done < <(xdotool search --onlyvisible --name ".*" 2>/dev/null || true)
          return 1
        }
        find_sized_window() {
          while IFS= read -r window; do
            local geometry width height
            geometry="$(xdotool getwindowgeometry --shell "$window" 2>/dev/null || true)"
            if [[ "$geometry" =~ WIDTH=([0-9]+) ]]; then
              width="${BASH_REMATCH[1]}"
            else
              width=""
            fi
            if [[ "$geometry" =~ HEIGHT=([0-9]+) ]]; then
              height="${BASH_REMATCH[1]}"
            else
              height=""
            fi
            if [[ "$width" =~ ^[0-9]+$ && "$height" =~ ^[0-9]+$ ]] && (( width >= 600 && width < 1200 && height >= 400 && height < 900 )); then
              printf "%s|%s|%s\n" "$window" "$width" "$height"
              return 0
            fi
          done < <(xdotool search --onlyvisible --name ".*" 2>/dev/null || true)
          return 1
        }
        list_visible_windows() {
          while IFS= read -r window; do
            printf "window=%s pid=%s geometry=%q title=%q class=%q\n" \
              "$window" \
              "$(xdotool getwindowpid "$window" 2>/dev/null || echo unknown)" \
              "$(xdotool getwindowgeometry --shell "$window" 2>/dev/null | tr "\\n" " " || true)" \
              "$(xdotool getwindowname "$window" 2>/dev/null || true)" \
              "$(xdotool getwindowclassname "$window" 2>/dev/null || true)"
            if command -v xprop >/dev/null 2>&1; then
              xprop -id "$window" WM_NAME _NET_WM_NAME WM_CLASS _NET_WM_PID 2>/dev/null || true
            fi
          done < <(xdotool search --onlyvisible --name ".*" 2>/dev/null || true)
          if command -v xwininfo >/dev/null 2>&1; then
            xwininfo -root -tree 2>&1 || true
          fi
          ps -eo pid,ppid,stat,cmd | grep -E "[a]kasha-ui|[A]ppRun" || true
        }
        cd "$(dirname "$app")"
        xdpyinfo >/dev/null || { echo "Xvfb did not accept an X11 connection" >&2; exit 1; }
        openbox --sm-disable >"$log_file.wm" 2>&1 &
        wm_pid=$!
        wm_ready=0
        for _ in $(seq 1 20); do
          if xprop -root _NET_SUPPORTING_WM_CHECK 2>/dev/null | grep -q "window id"; then
            wm_ready=1
            break
          fi
          if ! kill -0 "$wm_pid" 2>/dev/null; then
            echo "Openbox exited before the desktop smoke started" >&2
            cat "$log_file.wm" >&2 || true
            exit 1
          fi
          sleep 0.25
        done
        if [[ "$wm_ready" != 1 ]]; then
          echo "Openbox did not register with the X server" >&2
          cat "$log_file.wm" >&2 || true
          exit 1
        fi
        ./AppRun >"$log_file" 2>&1 &
        pid=$!
        cleanup_ui() {
          kill "$pid" 2>/dev/null || true
          wait "$pid" 2>/dev/null || true
          kill "$wm_pid" 2>/dev/null || true
          wait "$wm_pid" 2>/dev/null || true
        }
        trap cleanup_ui EXIT
        window=""
        for _ in $(seq 1 120); do
          if ! kill -0 "$pid" 2>/dev/null; then
            echo "Akasha UI exited before creating a window" >&2
            cat "$log_file" >&2 || true
            exit 1
          fi
          if window="$(find_akasha_window)"; then
            echo "ui_window=$window" >&2
            break
          fi
          if window="$(find_sized_window)"; then
            echo "ui_window_without_metadata=$window" >&2
            break
          fi
          sleep 0.5
        done
        if [[ -z "$window" ]]; then
          echo "Akasha UI did not create a visible window" >&2
          list_visible_windows >&2 || true
          cat "$log_file" >&2 || true
          exit 1
        fi
        # A mapped X11 window alone can be an empty WebKit shell. Confirm that
        # the first-run page rendered visible product text before passing smoke.
        for _ in $(seq 1 10); do
          scrot -o "$screenshot"
          tesseract "$screenshot" stdout 2>/dev/null | tee "$screen_text_file" || true
          if grep -Eiq "premier lancement|bienvenue|votre (message|demande)|welcome|your message" "$screen_text_file"; then
            echo "ui_rendered_text=passed"
            exit 0
          fi
          sleep 2
        done
        echo "Akasha UI window appeared but the first-run page text was not rendered" >&2
        echo "ocr_text=$(tr "\n" " " < "$screen_text_file" 2>/dev/null || true)" >&2
        list_visible_windows >&2 || true
        cat "$log_file" >&2 || true
        exit 1
      ' _ "$app" "$WORK/ui.log" "$WORK/ui-screenshot.png" "$WORK/ui-screen.txt"; then
        log "::error::Linux desktop UI launch failed"
        return 1
      fi
      log "ui_launch=passed platform=Linux window=Akasha"
      ;;
    Darwin)
      local app="$ROOT/ui/macos/Akasha.app"
      local binary="$app/Contents/MacOS/akasha-ui"
      [[ -x "$binary" ]] || { log "::error::macOS desktop UI executable is missing from the full archive"; return 1; }
      local file_description
      local ui_arch
      file_description="$(file "$binary")"
      if [[ "$ARTIFACT_NAME" == *"macos-x86_64"* ]] && [[ "$file_description" != *"x86_64"* ]]; then
        log "::error::Intel macOS archive contains an incompatible UI binary: $file_description"
        return 1
      fi
      if [[ "$ARTIFACT_NAME" == *"macos-aarch64"* ]] && [[ "$file_description" != *"arm64"* ]]; then
        log "::error::ARM64 macOS archive contains an incompatible UI binary: $file_description"
        return 1
      fi
      if [[ "$file_description" == *"arm64"* ]]; then
        ui_arch="arm64"
      elif [[ "$file_description" == *"x86_64"* ]]; then
        ui_arch="x86_64"
      else
        log "::error::unsupported macOS UI binary architecture: $file_description"
        return 1
      fi
      if ! /usr/bin/open -n "$app" >"$WORK/ui.log" 2>&1; then
        log "::error::macOS desktop UI launch command failed"
        cat "$WORK/ui.log" >&2 || true
        return 1
      fi
      for _ in $(seq 1 60); do
        UIPID="$(pgrep -f 'Akasha.app/Contents/MacOS/akasha-ui' | head -n 1 || true)"
        [[ -z "$UIPID" ]] || break
        sleep 0.5
      done
      if [[ -z "${UIPID:-}" ]]; then
        log "::error::macOS desktop UI process did not start"
        cat "$WORK/ui.log" >&2 || true
        return 1
      fi
      log "ui_launch=passed platform=macOS binary_arch=$ui_arch"
      kill "$UIPID" 2>/dev/null || true
      UIPID=""
      ;;
    *)
      log "::error::unsupported UI smoke platform: $(uname -s)"
      return 1
      ;;
  esac
}

# Exercise one explicitly routed specialist request, not the multi-agent orchestrator.
# provider/max_tokens are not accepted by /api/message in this published release.
BODY='{"message":"Return only the exact text on the next line, without punctuation or explanation:\nAKASHA_OK","composer_mode":"technical_writer"}'
INF_START=$(date +%s)
TASK_JSON=$(curl -sf -X POST -H "Content-Type: application/json" -d "$BODY" "${BASE}/api/message")
TASK_ID=$(echo "$TASK_JSON" | python3 -c "import json,sys; print(json.load(sys.stdin).get('task_id',''))")
[[ -n "$TASK_ID" ]] || { log "::error::no task_id: $TASK_JSON"; exit 1; }
log "task_id=$TASK_ID"

deadline=$((INF_START + INFERENCE_TIMEOUT_SECS))
while [[ $(date +%s) -lt $deadline ]]; do
  sleep 2
  T=$(curl -sf "${BASE}/api/tasks/${TASK_ID}")
  printf '%s\n' "$T" > "$WORK/task.raw.json"
  ST=$(printf '%s\n' "$T" | python3 -c "import json,sys; print(json.load(sys.stdin).get('status',''))")
  if [[ "$ST" == "done" || "$ST" == "completed" ]]; then
    INF_END=$(date +%s)
    log "first_inference_duration_s=$((INF_END - INF_START))"
    if ! curl -sf "$BASE/api/router/embedded-status" > "$WORK/embedded-status-after.json"; then
      log "::error::post-turn embedded status unavailable"
    fi
    TURN_OK=0
    if python3 - "$WORK" "$TASK_ID" <<'PY'
import json
from pathlib import Path
import sys

work = Path(sys.argv[1])
task = json.loads((work / "task.raw.json").read_text(encoding="utf-8"))
before = json.loads((work / "embedded-status.json").read_text(encoding="utf-8"))
after = json.loads((work / "embedded-status-after.json").read_text(encoding="utf-8"))
outcome = task.get("outcome")
reply = outcome.get("response") if isinstance(outcome, dict) else None
facts = {
    "completed": task.get("task_id") == sys.argv[2] and task.get("status") in ("completed", "done"),
    "route": task.get("assigned_agent") == "technical_writer" and task.get("last_turn_model_used") == "default",
    "token_counts_positive": all(
        type(n) is int and n > 0 for n in (task.get("last_turn_tokens_in"), task.get("last_turn_tokens_out"))
    ),
    "exact_answer": isinstance(reply, str) and reply.strip() == "AKASHA_OK",
    "cold": before.get("embedded_available") is True and before.get("embedded_loaded") is False,
    "backend_loaded": after.get("embedded_available") is True and after.get("embedded_loaded") is True
                      and after.get("backend") == "candle" and after.get("device") == "cpu",
}
# Do not retain prompts, progress, reasoning or untrusted generated text.
record = {key: task.get(key) for key in ("task_id", "status", "last_turn_tokens_in", "last_turn_tokens_out")}
record["checks"] = facts
(work / "task.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
print("first_turn=" + json.dumps(facts))
if not all(facts.values()):
    raise SystemExit(1)
PY
    then
      if [[ "$INF_END" -le "$deadline" ]]; then
        TURN_OK=1
        TOKENS_OUT=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["last_turn_tokens_out"])' "$WORK/task.json")
        log "first_inference=passed model=default backend=candle tokens_out=$TOKENS_OUT reply_marker=AKASHA_OK"
      fi
    fi
    smoke_desktop_ui
    if [[ "$TURN_OK" != 1 || "$DOCTOR_OK" != 1 ]]; then
      log "::error::first_turn_passed=$TURN_OK doctor_passed=$DOCTOR_OK"
      exit 1
    fi
    log "smoke OK: $RELEASE_TAG $ARTIFACT_NAME on $(uname -s)/$(uname -m)"
    exit 0
  fi
  if [[ "$ST" == "failed" || "$ST" == "error" ]]; then
    log "::error::task failed"
    smoke_desktop_ui
    exit 1
  fi
done

log "::error::inference timed out after ${INFERENCE_TIMEOUT_SECS}s"
if [[ -f "$WORK/task.json" ]]; then
  python3 -m json.tool "$WORK/task.json" | tee -a "$LOG"
fi
curl -sf "${BASE}/api/router/embedded-status" | tee "$WORK/embedded-status.json" | tee -a "$LOG" || true
smoke_desktop_ui
exit 1
