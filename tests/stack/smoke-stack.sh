#!/usr/bin/env bash
# Boot a real stack and assert what the launcher's hermetic suite cannot.
#
#   tests/stack/smoke-stack.sh up local          # boot and check a stack of :local images; leave it up
#   tests/stack/smoke-stack.sh e2e               # run the end-to-end specs beside it: those marked neither slow, model nor workers
#   tests/stack/smoke-stack.sh e2e --model gemma4:26b -- -m slow specs/test_21_large_document.py
#                                                # a knowledge base bound to another model, and pytest's arguments after --
#   tests/stack/smoke-stack.sh workers --model gemma4:26b
#                                                # a second worker beside the first, and the specs of the two
#   tests/stack/smoke-stack.sh down              # stop it, and check every port is released
#   tests/stack/smoke-stack.sh run 0.6.5 --e2e   # up, e2e and down in one run
#
# The launcher CLI is installed separately as `xynolog`; set XYNOLOG to use a
# specific executable. This repository owns only the images and their build.
# IMAGES is the tag `up` is given, written into the stack documents xynolog init
# creates. For `local`, build the images first with `make build`.
#
# THE LAUNCHER has a home of its own here, which UP makes and DOWN removes. So
# whatever version it is, it neither reads nor changes a person's settings,
# keys and knowledge bases. bin/xynolog in that home is the launcher at home
# there: every command here runs it, and a person reads a failed run with it.
# The containers are the machine's all the same, and a launcher replaces, by
# its name, one it has no record of. So before UP starts or stops anything it
# asks the launcher which ports the start claims, and refuses while one is held.
#
# UP asserts, and nothing more: that every health gate opens against a real
# service at a real route, and that the realm the start CREATES through
# Keycloak's admin API answers. Its knowledge base is exactly what a new user
# makes: `init` with only the did:web domain, then `start` with no --config, so
# the documents init writes and the Inference document it records are what boot.
# A new KB that could not start is the defect this check found on its first run.
# A failed `up` stops what it started; the launcher has already printed the last
# lines of the container whose health gate failed.
#
# E2E asks what a model does, which UP does not. Each run makes a knowledge
# base of its own beside UP's, as `init` makes one, with a domain no other run
# has, bound to init's model or the one --model names (init's is the smallest
# that serves a first knowledge base; the slow specs ask more of a model than
# it has), on the images UP's documents name: its start joins the shared
# containers UP's left running and gives it a gateway port of its own. It makes
# a user in that knowledge base's realm with `useradd`, then runs the specs
# against its gateway in their container (e2e/run.sh): less those marked slow,
# model or workers, unless the arguments after --, which are pytest's,
# have a -m of their own. Then it reads the knowledge base's job queue from
# `xynolog status` until nothing is pending or running: a job the suite started
# that no worker claimed, or that none finished, fails the run though every
# test passed. On exit, when everything passed, it stops, cleans and forgets
# that knowledge base, leaving UP's running; when anything failed it leaves it
# running, its logs, jobs and traces there to read. However the run ends, DOWN
# finds it: it is on record from before it is made.
# The suite's assertions are made against a knowledge base no earlier run
# touched: some of them hold only on a fresh one. The suite's SDK is that of
# the artifact bundle `make build` builds the images with: the one
# SDK_ARTIFACTS names, or the one the checkout SDK_REPO names resolves.
# XYNOLOG_BUS_LOG reaches the suite as it is set here: with it, the suite's
# report holds the bus log of each test's clients.
#
# WORKERS makes a knowledge base and a user as E2E does, and tries there what
# takes two workers: each does the job asked of it by name; and a job whose
# worker is killed is given back when that worker is switched off, and done by
# the other. No spec can switch a worker on or off, so each of those in
# e2e/specs/test_32_two_workers.py runs by itself, between the launcher's
# commands. Each step needs the one before it, so the first that fails ends the
# run. The specs marked model are among them: the model has to be one that
# passes those.
#
# DOWN stops each knowledge base an E2E or WORKERS left, then UP's, and
# asserts that every port their starts claimed is released. Then it removes
# them, their stores and the launcher's home, but never a directory SMOKE_KB
# names. While a port is held it removes nothing, so that it can be run again.
#
# THE STATE between them is under the user's cache directory: the launcher's
# home, the ports claimed, the knowledge bases made, and UP's knowledge base,
# unless SMOKE_KB names another place for that.
#
# Requires: a responding container runtime (CONTAINER_RUNTIME selects one), git, curl, lsof, nc; for
# E2E and WORKERS, python3 and SDK_ARTIFACTS or SDK_REPO.

set -uo pipefail

SELF="${BASH_SOURCE[0]}"
usage() {
  {
    echo "usage: $SELF up <images-tag>          e.g. $SELF up local"
    echo "       $SELF e2e [--model <model>] [-- <pytest-argument>...]"
    echo "       $SELF workers --model <model>"
    echo "       $SELF down"
    echo "       $SELF run <images-tag> [--e2e [--model <model>] [-- <pytest-argument>...]]"
  } >&2
  exit 2
}
COMMAND="${1:-}"
[ $# -gt 0 ] && shift
E2E=false
# What follows the name of e2e, which run passes on to its own, or of workers.
E2E_OPTIONS=()
case "$COMMAND" in
  up)
    [ $# -eq 1 ] && [ -n "$1" ] || usage
    IMAGES="$1" ;;
  run)
    [ $# -ge 1 ] && [ -n "$1" ] || usage
    IMAGES="$1"
    shift
    if [ $# -gt 0 ]; then
      [ "$1" = --e2e ] || usage
      shift
      E2E=true
      [ $# -eq 0 ] || E2E_OPTIONS=("$@")
    fi ;;
  e2e)
    E2E=true
    [ $# -eq 0 ] || E2E_OPTIONS=("$@") ;;
  workers)
    [ $# -eq 2 ] && [ "$1" = --model ] || usage
    E2E_OPTIONS=("$@") ;;
  down) [ $# -eq 0 ] || usage ;;
  *) usage ;;
esac
# The model the run's knowledge base is bound to when init's is not the one, and e2e's arguments for
# pytest: a -m after this one takes its place.
E2E_KB_MODEL=
SUITE=(-m "not slow and not model and not workers")
set -- ${E2E_OPTIONS[@]+"${E2E_OPTIONS[@]}"}
while [ $# -gt 0 ]; do
  case "$1" in
    --model)
      [ $# -ge 2 ] && [ -n "$2" ] || usage
      E2E_KB_MODEL="$2"
      shift 2 ;;
    --)
      shift
      [ $# -eq 0 ] || SUITE+=("$@")
      break ;;
    *) usage ;;
  esac
done

if [ "$COMMAND" = run ]; then
  bash "$SELF" up "$IMAGES" || exit 1
  trap 'bash "$SELF" down >/dev/null; exit 1' INT TERM
  STATUS=0
  if [ "$E2E" = true ]; then bash "$SELF" e2e ${E2E_OPTIONS[@]+"${E2E_OPTIONS[@]}"} || STATUS=1; fi
  bash "$SELF" down || STATUS=1
  exit "$STATUS"
fi

REPO_ROOT="$(cd "$(dirname "$SELF")/../.." && pwd)"
source "$REPO_ROOT/build-tools/container-runtime.sh"
RUNTIME=$(detect_container_runtime) || exit 2
for TOOL in lsof nc; do
  if ! command -v "$TOOL" >/dev/null; then
    echo "The stack smoke test needs $TOOL, to see which ports are held." >&2
    exit 2
  fi
done

# Where a knowledge base has its stack documents, from its root. e2e/tests/test_stack_smoke.py holds both to Protocol's layout.
STACK=.xyno/stack
KNOWLEDGE_BASE=$STACK/knowledge-base.yaml

STATE="${XDG_CACHE_HOME:-$HOME/.cache}/xynolog/stack-smoke"
KB="${SMOKE_KB:-$STATE/kb}"
LAUNCHER_HOME="$STATE/launcher"
# A line for each port a start claimed. Until it is there, nothing has been started.
CLAIMED="$STATE/claimed"
# A line for each knowledge base an e2e or workers makes. One that is gone was stopped first.
MADE="$STATE/made"

# A command that names no knowledge base is for the one it runs in, unless this names another.
unset XYNOLOG_ROOT

# xynolog: the launcher, at home in LAUNCHER_HOME; show each invocation on fd 3.
exec 3>&1
xynolog() {
  { printf '  $ xynolog'; printf ' %q' "$@"; printf '\n'; } >&3
  "$LAUNCHER_HOME/bin/xynolog" "$@"
}

# make_home <launcher>: LAUNCHER_HOME, with two programs in its bin. xynolog is
# that launcher at home there; on Linux it looks at two XDG directories before
# its home, so it is given neither. It finds the container runtime first on its
# PATH, given back the home of whoever runs this: Podman keeps its images there,
# and Docker's client which engine to ask.
make_home() {
  local runtime name theirs=""
  runtime=$(command -v "$RUNTIME") && mkdir -p "$LAUNCHER_HOME/bin" || return 1
  for name in HOME XDG_DATA_HOME XDG_STATE_HOME; do
    [ -z "${!name:-}" ] || theirs+=$(printf ' %s=%q' "$name" "${!name}")
  done
  {
    echo '#!/usr/bin/env bash'
    printf 'exec env%s %q "$@"\n' "$theirs" "$runtime"
  } > "$LAUNCHER_HOME/bin/$RUNTIME" || return 1
  {
    echo '#!/usr/bin/env bash'
    echo 'unset XDG_DATA_HOME XDG_STATE_HOME'
    printf 'export HOME=%q PATH=%q:"$PATH"\n' "$LAUNCHER_HOME" "$LAUNCHER_HOME/bin"
    printf 'exec %q "$@"\n' "$1"
  } > "$LAUNCHER_HOME/bin/xynolog" || return 1
  chmod +x "$LAUNCHER_HOME/bin/$RUNTIME" "$LAUNCHER_HOME/bin/xynolog"
}

PASS=0; FAIL=0
ok()    { printf '  \033[32mok\033[0m   %s\n' "$1"; PASS=$((PASS+1)); }
bad()   { printf '  \033[31mFAIL\033[0m %s\n' "$1"; FAIL=$((FAIL+1)); }
head_() { printf '\n\033[1m%s\033[0m\n' "$1"; }
summary() { printf '\n%d passed, %d failed\n' "$PASS" "$FAIL"; [ "$FAIL" -eq 0 ]; }

# init_kb <directory> <domain> <images-tag> [<model>]: a knowledge base as a new
# user makes one, its documents naming the tag's images, bound to the model
# named or to init's. The images are the documents' to name: init names
# :latest, and the run names the set it was given, as a person choosing a
# release would.
init_kb() {
  local dir="$1" domain="$2" tag="$3" doc
  # The domain is the one setting with no safe default, so it is the one flag a new user's init needs.
  local flags=(--domain "$domain")
  [ $# -lt 4 ] || flags+=(--model "$4")
  head_ "A new knowledge base: xynolog init in $dir"
  mkdir -p "$dir" && cd "$dir" || return 1
  git init -q && git config user.email smoke@example.com && git config user.name smoke
  if xynolog init --yes "${flags[@]}" >/dev/null; then
    ok "xynolog init ${flags[*]} made it, with a config the plan deriver accepts"
  else
    bad "xynolog init ${flags[*]} refused"; return 1
  fi
  for doc in "$dir/$STACK"/*.yaml; do
    sed "s#\(ghcr.io/xynoros/xynolog-[a-z]*\):latest#\1:$tag#" "$doc" > "$doc.next" && mv "$doc.next" "$doc"
  done
  if ! grep -q "ghcr.io/xynoros/xynolog-[a-z]*:$tag" "$dir/$STACK"/*.yaml; then
    bad "no document in $dir/$STACK names a :$tag image"; return 1
  elif [ "$tag" != latest ] && grep -q 'ghcr.io/xynoros/xynolog-[a-z]*:latest' "$dir/$STACK"/*.yaml; then
    bad "a document still names a :latest image"; return 1
  else
    ok "the documents name the :$tag images"
  fi
}

# gateway_of <directory>: where clients reach that knowledge base's gateway,
# spec.gateway.publicURL of its KnowledgeBase document.
gateway_of() {
  awk '/^  gateway:/ { inside = 1; next } /^  [^ ]/ { inside = 0 } inside && /^    publicURL:/ { print $2; exit }' "$1/$KNOWLEDGE_BASE"
}

# claims [<argument of start>...]: the ports that start claims, as the
# launcher's own plan of it lists them. Ollama's is named apart there, and is
# not among them: a start uses the one that answers.
claims() {
  local ports
  ports=$(xynolog start --dry-run --runtime "$RUNTIME" "$@" | sed -n 's/^# require free ports: //p' | tr ' ' '\n') \
    && [ -n "$ports" ] && printf '%s\n' "$ports"
}

# held <port>...: those that something listens on. lsof sees every address, but
# only the listeners of whoever asks; nc sees anybody's, but only at localhost.
held() {
  local port
  for port in "$@"; do
    if [ -n "$(lsof -nP -iTCP:"$port" -sTCP:LISTEN 2>/dev/null)" ] || nc -z localhost "$port" 2>/dev/null; then
      printf ' %s' "$port"
    fi
  done
}

# start_kb: start the knowledge base standing here. No --config: a new KB
# records the config it was made with, and `start` reads that. Its defaults
# serve inference and embedding from Ollama: the host's when one answers,
# otherwise a container that pulls the two small models.
start_kb() {
  head_ "Boot from :$1 on $RUNTIME"
  if xynolog start --runtime "$RUNTIME"; then
    ok "every health gate opened against a real service"
  else
    bad "start failed: the launcher's reason is above"; return 1
  fi
}

# stop_kb <directory>: its stack alone. The shared containers stop with the
# last knowledge base recorded, so stopping E2E's leaves UP's running.
stop_kb() { xynolog stop --root "$1" --runtime "$RUNTIME" >/dev/null 2>&1; }

# take_down: each knowledge base a run left, then UP's, stopped; then
# everything the runs made, gone. UP's stops last, since the shared containers
# stop with the last knowledge base recorded. A port still held may be a
# container's that did not stop, so then what the launcher has recorded stays.
take_down() {
  local kb left=() store still
  if [ -f "$MADE" ]; then
    while IFS= read -r kb; do [ ! -e "$kb" ] || left+=("$kb"); done < "$MADE"
  fi
  if [ -f "$CLAIMED" ]; then
    for kb in ${left[@]+"${left[@]}"} "$KB"; do stop_kb "$kb"; done
    still=$(held $(sort -nu "$CLAIMED"))
    if [ -n "$still" ]; then
      bad "still held:$still. Everything is kept, for another down"; return 1
    fi
    ok "no stack port still held"
    # Containers wrote the stores, on Linux as users of their own, so the
    # launcher empties them. The machine's go first: while one is there, the
    # clean of a knowledge base runs its server, to delete its part of it.
    for store in identity-store vectors; do xynolog clean --shared --store "$store" >/dev/null 2>&1; done
    for kb in ${left[@]+"${left[@]}"} "$KB"; do xynolog clean --root "$kb" >/dev/null 2>&1; done
  fi
  for kb in ${left[@]+"${left[@]}"}; do
    if rm -rf "$(dirname "$kb")"; then echo "  removed $kb, which a run left"; else bad "$kb could not be removed"; fi
  done
  if rm -rf "$STATE"; then ok "nothing of it is left at $STATE"; else bad "$STATE could not be removed"; fi
}

if [ "$COMMAND" = up ]; then
  XYNOLOG="${XYNOLOG:-$(command -v xynolog || true)}"
  if [ -z "$XYNOLOG" ] || [ ! -x "$XYNOLOG" ]; then
    echo "The stack smoke test needs the xynolog CLI. Install it or set XYNOLOG to its executable path." >&2
    exit 2
  fi
  # Each command runs it from a directory of its own.
  case "$XYNOLOG" in /*) ;; *) XYNOLOG="$PWD/$XYNOLOG" ;; esac
  if [ -e "$STATE" ]; then
    echo "A stack from an earlier up is still recorded at $STATE: take it down first (tests/stack/smoke-stack.sh down)." >&2
    exit 1
  fi
  SUCCEEDED=false
  trap 'cd / && [ "$SUCCEEDED" = true ] || take_down' EXIT
  head_ "The launcher, in a home of its own"
  if make_home "$XYNOLOG" && VERSION=$(xynolog --version); then
    ok "$XYNOLOG ($VERSION), at home in $LAUNCHER_HOME"
  else
    bad "$XYNOLOG does not run at home in $LAUNCHER_HOME"; exit 1
  fi
  init_kb "$KB" example.github.io:stack-smoke "$IMAGES" || exit 1
  # The workers are the machine's, so their image is named in its own document
  # (`settings worker --path`, which writes one where there is none).
  if ! WORKER_DOC=$(xynolog settings worker --path); then
    bad "the launcher named no worker document"; exit 1
  fi
  sed "s#\(ghcr.io/xynoros/xynolog-worker\):[^[:space:]]*#\1:$IMAGES#" "$WORKER_DOC" > "$WORKER_DOC.next" && mv "$WORKER_DOC.next" "$WORKER_DOC"
  if grep -q "image: ghcr.io/xynoros/xynolog-worker:$IMAGES\$" "$WORKER_DOC"; then
    ok "the worker's document names :$IMAGES"
  else
    bad "the worker's document ($WORKER_DOC) does not name :$IMAGES"; exit 1
  fi

  head_ "Nothing runs here that the start would replace"
  if ! PORTS=$(claims); then
    bad "the launcher's plan of the start lists no port it claims"; exit 1
  fi
  HELD=$(held $PORTS)
  if [ -n "$HELD" ]; then
    bad "held already:$HELD. Stop what holds them first; a stack of your own, with xynolog stop"; exit 1
  fi
  ok "nothing holds a port it claims:$(printf ' %s' $PORTS)"
  printf '%s\n' "$PORTS" > "$CLAIMED" || exit 1
  start_kb "$IMAGES" || exit 1

  head_ "Status"
  # `status --root` is the health-coded form: it exits non-zero when a core row
  # is unhealthy, so the exit status IS the assertion.
  if xynolog status --root "$KB"; then ok "every core row healthy"; else bad "a core row is unhealthy"; fi

  head_ "The realm the start created"
  # The knowledge base's realm is its key, made from the domain init was given.
  # A new KB's Keycloak holds no realm until the start creates it. The issuer is
  # where the gateway's protected-resource metadata (RFC 9728) sends a client to
  # sign in: the runtime decides the host it is published on, so it is read,
  # never assumed.
  REALM=example.github.io-stack-smoke
  ISSUER=$(curl -fs "$(gateway_of "$KB")/.well-known/oauth-protected-resource" \
    | grep -o '"authorization_servers"[^]]*' | grep -o 'https\{0,1\}://[^"]*' | head -1)
  case "$ISSUER" in
    */realms/"$REALM") ok "the gateway names realm '$REALM' at $ISSUER" ;;
    *) bad "the gateway names no issuer of realm '$REALM' (read '$ISSUER')" ;;
  esac
  if curl -fs "$ISSUER/.well-known/openid-configuration" >/dev/null; then
    ok "the issuer's discovery answers"
  else
    bad "the issuer's discovery does not answer at $ISSUER"
  fi
  summary || exit 1
  SUCCEEDED=true
  echo "The stack is up from $KB. Run the e2e tier beside it with the e2e command; stop it with tests/stack/smoke-stack.sh down."
  echo "Its launcher is $LAUNCHER_HOME/bin/xynolog."
  exit 0
fi

if [ "$COMMAND" = down ]; then
  if [ ! -e "$LAUNCHER_HOME" ]; then
    echo "No stack from up is recorded at $STATE: nothing to take down." >&2
    exit 1
  fi
  head_ "Stop releases every claimed port"
  take_down
  summary
  exit
fi

# e2e and workers, each at a knowledge base of its own
if [ ! -e "$LAUNCHER_HOME" ] || ! xynolog status --root "$KB" >/dev/null 2>&1; then
  echo "No healthy stack from up at $KB: bring one up first (tests/stack/smoke-stack.sh up)." >&2
  exit 1
fi
IMAGES=$(grep -ho -m1 'ghcr.io/xynoros/xynolog-gateway:[^[:space:]]*' "$KB/$KNOWLEDGE_BASE" | sed 's/.*://')
if [ -z "$IMAGES" ]; then
  echo "$KB/$KNOWLEDGE_BASE names no gateway image, so the images up ran cannot be read." >&2
  exit 1
fi
head_ "The suite's SDK"
# e2e/run.sh takes it from this bundle, made before the knowledge base is: a run that can have none
# makes neither.
if BUNDLE=$(bash "$REPO_ROOT/build-tools/prepare-sdk-artifacts.sh" python); then
  ok "that of $BUNDLE"
else
  bad "no SDK artifact bundle to install it from: the reason is above"; exit 1
fi
RUN=$(od -An -N4 -tx1 /dev/urandom | tr -d ' \n')
RUN_DIRECTORY=$(mktemp -d) || exit 1
E2E_KB="$RUN_DIRECTORY/kb"
printf '%s\n' "$E2E_KB" >> "$MADE" || exit 1
# finish: a run that passed leaves nothing behind. One that failed leaves its
# knowledge base running, its logs, jobs and traces there to read, for DOWN to
# stop and remove. So does one whose knowledge base did not stop: a terminal
# that is closed ends this run, and then the launcher it stops with. The
# launcher takes a knowledge base it forgets off its workers' lists.
finish() {
  cd / || return
  if [ "$FAIL" -eq 0 ] && stop_kb "$E2E_KB"; then
    xynolog clean --root "$E2E_KB" >/dev/null 2>&1
    xynolog forget "$E2E_KB" >/dev/null 2>&1
    rm -rf "$RUN_DIRECTORY"
  else
    echo "Left the knowledge base at $E2E_KB running. Read what failed with its launcher, $LAUNCHER_HOME/bin/xynolog; tests/stack/smoke-stack.sh down stops and removes it."
    [ "$COMMAND" = e2e ] || echo "The second worker may still be there for the next knowledge base too: take the stack down before another e2e or workers."
  fi
}
trap finish EXIT
init_kb "$E2E_KB" "example.github.io:e2e-$RUN" "$IMAGES" ${E2E_KB_MODEL:+"$E2E_KB_MODEL"} || exit 1
if ! claims >> "$CLAIMED"; then
  bad "the launcher's plan of the start lists no port it claims"; exit 1
fi
start_kb "$IMAGES" || exit 1
# A port of its own beside up's.
GATEWAY=$(gateway_of "$E2E_KB")
if [ -z "$GATEWAY" ]; then
  bad "$E2E_KB/$KNOWLEDGE_BASE names no spec.gateway.publicURL"; exit 1
fi

head_ "Someone to sign in as"
# A fresh realm has no users. The suite's is made here, with a password made
# here and known to nothing else. The password goes to useradd on stdin and to
# the suite's container by name from this environment, never in an argument.
E2E_EMAIL=e2e@example.com
E2E_PASSWORD=$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')
export E2E_EMAIL E2E_PASSWORD
if ! printf '%s\n' "$E2E_PASSWORD" | xynolog useradd --email "$E2E_EMAIL" --runtime "$RUNTIME" >/dev/null; then
  bad "useradd refused $E2E_EMAIL, so the suite has no one to sign in as"; exit 1
fi
ok "useradd made $E2E_EMAIL in the realm"

# suite <argument of pytest>...: the specs they choose, against the run's knowledge base.
suite() {
  local started=$SECONDS
  head_ "e2e/run.sh$(printf ' %q' "$@"), against $GATEWAY"
  # Without fd 3: its probe of the engine leaves a sleep behind, which would hold this script's output
  # open, and whoever reads that through a pipe would wait for it.
  if CONTAINER_RUNTIME="$RUNTIME" E2E_GATEWAY_URL="$GATEWAY" "$REPO_ROOT/e2e/run.sh" "$@" 3>&-; then
    ok "the specs passed ($((SECONDS - started))s)"
  else
    bad "the specs failed ($((SECONDS - started))s): e2e/test-results holds the report, and what the stack did meanwhile"
    return 1
  fi
}

# told <what it has to say>... -- <argument of xynolog>...: the launcher does it, and says each of them.
told() {
  local expected=() output words
  while [ "$1" != -- ]; do expected+=("$1"); shift; done
  shift
  if ! output=$(xynolog "$@" 2>&1); then
    printf '%s\n' "$output"
    bad "xynolog $* refused: its reason is above"; return 1
  fi
  printf '%s\n' "$output"
  for words in "${expected[@]}"; do
    case "$output" in
      *"$words"*) ok "$words" ;;
      *) bad "xynolog $* did not say \"$words\""; return 1 ;;
    esac
  done
}

# two_workers: the steps of WORKERS, up to the first that fails.
two_workers() {
  local specs=specs/test_32_two_workers.py
  head_ "A second worker, with another model"
  told "added second" -- worker add second --inference ollama --model gemma3:1b || return 1
  told "second is on" -- worker kb add --worker second --root "$E2E_KB" || return 1
  if ! claims --worker second --root "$E2E_KB" >> "$CLAIMED"; then
    bad "the launcher's plan of the second worker lists no port it claims"; return 1
  fi
  told "worker local" "worker second" -- status --root "$E2E_KB" || return 1
  suite -m workers "$specs::test_each_of_two_workers_does_the_job_asked_of_it" || return 1
  suite -m model specs/test_18_engines.py specs/test_19_worker_vitals.py || return 1

  head_ "The second worker, stopped and started by itself"
  told "Worker second stopped" -- stop --worker second || return 1
  told "worker second — serves" -- start --worker second --root "$E2E_KB" --runtime "$RUNTIME" || return 1

  head_ "The first worker, switched off"
  told "local is off" -- worker kb remove --worker local --root "$E2E_KB" || return 1
  suite -m workers "$specs::test_the_second_takes_a_job_and_holds_it" || return 1

  head_ "The second worker, killed with a job in hand, then switched off"
  # Killed, since a worker that is stopped gives back its jobs itself.
  if "$RUNTIME" kill xynolog-worker-second >/dev/null; then
    ok "$RUNTIME killed xynolog-worker-second"
  else
    bad "$RUNTIME could not kill xynolog-worker-second"; return 1
  fi
  told "gave back 1 job" "second is off" -- worker kb remove --worker second --root "$E2E_KB" || return 1
  suite -m workers "$specs::test_the_job_of_a_worker_switched_off_waits_again" || return 1

  head_ "The first worker, switched on"
  told "local is on" -- worker kb add --worker local --root "$E2E_KB" || return 1
  suite -m workers "$specs::test_local_does_the_job_that_was_given_back" || return 1
  told "removed second" -- worker remove second
}

if [ "$COMMAND" = workers ]; then
  two_workers || exit 1
else
  suite "${SUITE[@]}"
fi

head_ "The knowledge base's job queue, after the suite"
# A job the suite started that no worker claimed, or that none finished, is a
# failure no test sees. Status reads the queue from the collector, which holds
# what the dispatcher last exported, up to 30 seconds old, so it is read until
# it reads empty, for two minutes.
QUEUE=""
for ATTEMPT in 1 2 3 4 5 6 7 8 9 10 11 12; do
  QUEUE=$(xynolog status --root "$E2E_KB" 2>/dev/null \
    | sed -n 's/^ *queue  *\([0-9][0-9]*\) pending[^0-9]*\([0-9][0-9]*\) running.*/\1 \2/p')
  [ "$QUEUE" = "0 0" ] && break
  [ "$ATTEMPT" -eq 12 ] || sleep 10
done
case "$QUEUE" in
  "0 0") ok "nothing pending or running" ;;
  "") bad "xynolog status printed no queue line for the knowledge base's dispatcher" ;;
  *) bad "${QUEUE% *} pending and ${QUEUE#* } running two minutes after the suite: a job it started was never claimed, or never finished" ;;
esac
summary
