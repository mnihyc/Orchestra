#!/usr/bin/env bash
# Put package mirrors that answer now at the head of the runner's mirror list.
#
# Hosted Linux runners read Ubuntu packages through a mirror list whose names have at times not
# resolved for hours, which no number of repeated installations outlasts. apt checks every index
# against the distribution's own keys, so which mirror serves a file never changes what is installed.
# A mirror that does not answer is taken off the list for this job; when none answers the list is
# left as it is and the caller's own repetition applies.
set -euo pipefail

# A third-party source that refuses its index fails every `apt-get update` (packages.microsoft.com answered
# 403 for a whole run, and five installations of the browser's packages failed on it), and the browser needs
# nothing from such a source: one whose index does not answer now is set aside for this job. The
# distribution's own sources are kept as they are.
shopt -s nullglob
for source in /etc/apt/sources.list.d/*.list /etc/apt/sources.list.d/*.sources; do
  if [[ $source == *.sources ]]; then
    entry=$(awk '/^URIs:/ && !u {u=$2} /^Suites:/ && !s {s=$2} END {if (u && s) print u, s}' "$source")
  else
    entry=$(awk '($1 == "deb" || $1 == "deb-src") && !done {i = 2; if ($i ~ /^\[/) {while ($i !~ /\]$/) i++; i++} print $i, $(i + 1); done = 1}' "$source")
  fi
  read -r uri suite <<< "$entry" || true
  [[ $uri == http* && -n $suite ]] || continue
  case "$uri" in *.ubuntu.com/*) continue ;; esac
  index="${uri%/}/dists/$suite/InRelease"
  [[ $suite == */ ]] && index="${uri%/}/${suite}InRelease"
  if ! curl --fail --silent --show-error --location --max-time 20 --output /dev/null "$index"; then
    printf '%s\n' "set aside for this job, its index does not answer: $uri ($source)"
    if [[ -w "$(dirname "$source")" ]]; then mv -- "$source" "$source.unanswered"; else sudo mv -- "$source" "$source.unanswered"; fi
  fi
done
shopt -u nullglob

list="${ORCH_CI_APT_MIRROR_LIST:-/etc/apt/apt-mirrors.txt}"
if [[ ! -f "$list" ]]; then
  printf '%s\n' "No mirror list at $list; apt keeps its own sources."
  exit 0
fi

codename=$(. /etc/os-release && printf '%s' "$VERSION_CODENAME")
# Ubuntu publishes amd64 and i386 under /ubuntu and every other architecture under /ubuntu-ports.
case "$(dpkg --print-architecture)" in
  amd64 | i386) path=ubuntu ;;
  *) path=ubuntu-ports ;;
esac
# Full public mirrors on names unrelated to the distribution's and to one another.
others=("https://mirror.us.leaseweb.net/$path/" "https://mirrors.ocf.berkeley.edu/$path/")
if [[ $path == ubuntu ]]; then
  others=("https://mirrors.edge.kernel.org/ubuntu/" "${others[@]}")
fi

mapfile -t listed < <(awk 'NF && $1 !~ /^#/ {print $1}' "$list")
answering=()
for mirror in "${listed[@]}" "${others[@]}"; do
  # Twenty seconds covers a slow mirror; a name that does not resolve fails at once.
  if curl --fail --silent --show-error --location --max-time 20 --output /dev/null \
      "${mirror%/}/dists/$codename/InRelease"; then
    printf '%s\n' "answers: $mirror"
    answering+=("$mirror")
  else
    printf '%s\n' "does not answer: $mirror"
  fi
done
if [[ ${#answering[@]} -eq 0 ]]; then
  printf '%s\n' 'No package mirror answers now; the list is left as it is.'
  exit 0
fi

rewritten=$(mktemp)
priority=0
for mirror in "${answering[@]}"; do
  priority=$((priority + 1))
  printf '%s\tpriority:%s\n' "$mirror" "$priority" >> "$rewritten"
done
if [[ -w "$list" ]]; then
  cat "$rewritten" > "$list"
else
  sudo tee "$list" < "$rewritten" > /dev/null
fi
rm -f -- "$rewritten"
printf '%s\n' "Package mirrors in use, in order:"
cat "$list"
