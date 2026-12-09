if [ "$(id -u)" -eq 0 ]; then
    echo 'Run ant3 install as the account that will run Ant³.' >&2
    exit 1
fi

set --
[ -x /bin/bash ] || set -- "$@" bash
if ! python3 -c 'import sys; sys.exit(sys.version_info < (3, 9))' 2>/dev/null; then
    set -- "$@" python3
fi
[ "$#" -gt 0 ] || exit 0

if [ -x /usr/bin/apt-get ] && command -v sudo >/dev/null; then
    sudo -- /usr/bin/apt-get update
    sudo -- /usr/bin/env NEEDRESTART_MODE=l /usr/bin/apt-get install -y --no-install-recommends "$@"
elif [ -x /usr/bin/dnf ] && command -v sudo >/dev/null; then
    sudo -- /usr/bin/dnf install -y "$@"
else
    echo 'Install Bash and Python 3.9 or later, then rerun ant3 install.' >&2
    exit 1
fi
