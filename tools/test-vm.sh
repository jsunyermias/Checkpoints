#!/bin/bash
# Fedora Cloud test guest for Checkpoints. See docs/ARCHITECTURE.md.
# Commands: create, start, ssh [command], deploy, app, stop, destroy.
# Use a dedicated test directory with a verified Fedora Cloud base.qcow2.
# The guest user has passwordless sudo and a test-only Polkit rule.
set -euo pipefail

PROJECT=$(cd "$(dirname "$0")/.." && pwd)
VM_DIR=${CHECKPOINTS_VM_DIR:-$HOME/.cache/checkpoints-lvm-vm}
WAYPIPE=${WAYPIPE:-$(command -v waypipe || echo "$HOME/.local/opt/waypipe/usr/bin/waypipe")}
PORT=${CHECKPOINTS_VM_PORT:-2223}
mkdir -p "$VM_DIR"
cd "$VM_DIR"

ssh_vm() {
    ssh -i key -p "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o LogLevel=ERROR -o ConnectTimeout=5 tester@127.0.0.1 "$@"
}

create() {
    [ -f base.qcow2 ] || { echo "Missing $VM_DIR/base.qcow2" >&2; exit 1; }
    [[ ! -e disk.qcow2 && ! -e lvm.qcow2 ]] || { echo "Guest disks already exist" >&2; exit 1; }
    [ -f key ] || ssh-keygen -q -t ed25519 -N "" -f key
    qemu-img create -q -f qcow2 -b base.qcow2 -F qcow2 disk.qcow2 10G
    qemu-img create -q -f qcow2 lvm.qcow2 2G
    mkdir -p seed
    printf 'instance-id: checkpoints-test\nlocal-hostname: checkpoints-test\n' > seed/meta-data
    cat > seed/user-data <<EOF
#cloud-config
users:
  - name: tester
    groups: [wheel]
    sudo: "ALL=(ALL) NOPASSWD:ALL"
    shell: /bin/bash
    ssh_authorized_keys:
      - $(cat key.pub)
packages: [snapper, lvm2, xfsprogs, policycoreutils-python-utils]
runcmd:
  # Each entry runs on its own, whatever became of the previous one: in one script it stops
  - |
    set -e
    pvcreate /dev/vdb
    vgcreate cptest /dev/vdb
    lvcreate --type thin-pool -L 1800M -n pool cptest
    lvcreate -V 2G -T cptest/pool -n ext
    lvcreate -V 2G -T cptest/pool -n xfs
    mkfs.ext4 -q /dev/cptest/ext
    mkfs.xfs -q /dev/cptest/xfs
    mkdir -p /srv/ext /srv/xfs
    echo '/dev/cptest/ext /srv/ext ext4 defaults 0 0' >> /etc/fstab
    echo '/dev/cptest/xfs /srv/xfs xfs defaults 0 0' >> /etc/fstab
    systemctl daemon-reload
    mount -a
    timedatectl set-timezone "$(timedatectl show -p Timezone --value 2>/dev/null || echo UTC)"
    semanage fcontext -a -t snapperd_data_t "/srv/(ext|xfs)/\.snapshots(/.*)?"
    restorecon -R /srv/ext /srv/xfs
    touch /var/lib/checkpoints-test-ready
EOF
    genisoimage -quiet -output seed.iso -volid cidata -joliet -rock seed/user-data seed/meta-data
    echo "Created in $VM_DIR"
}

# The mark stays after the first boot: what is used is checked each time
ready() {
    ssh_vm 'test -e /var/lib/checkpoints-test-ready && for v in ext:ext4 xfs:xfs; do
        test "$(findmnt -no SOURCE,FSTYPE "/srv/${v%:*}" | tr -s " ")" = "/dev/mapper/cptest-${v%:*} ${v#*:}" || exit 1
        test "$(sudo lvs --noheadings -o pool_lv "cptest/${v%:*}" | tr -d " ")" = pool || exit 1
    done && command -v snapper >/dev/null' 2>/dev/null
}

start() {
    qemu-system-x86_64 -enable-kvm -cpu host -smp 2 -m 2048 -name checkpoints-test \
        -drive file=disk.qcow2,if=virtio -drive file=lvm.qcow2,if=virtio \
        -drive file=seed.iso,media=cdrom,readonly=on \
        -netdev "user,id=net0,hostfwd=tcp:127.0.0.1:$PORT-:22" -device virtio-net-pci,netdev=net0 \
        -display none -serial file:serial.log -daemonize -pidfile vm.pid
    echo -n "Waiting for SSH"
    for _ in $(seq 120); do
        ssh_vm true 2>/dev/null && { echo; break; }
        echo -n .; sleep 2
    done
    echo -n "Waiting for first-boot setup"
    for _ in $(seq 300); do
        ready && { echo; echo Ready; return; }
        echo -n .; sleep 2
    done
    echo; echo "Setup did not finish: see $VM_DIR/serial.log" >&2; exit 1
}

deploy() {
    local stage
    stage=$(mktemp -d)
    trap 'rm -rf "$stage"' RETURN
    make -C "$PROJECT" PROFILE=debug
    make -C "$PROJECT" install PROFILE=debug DESTDIR="$stage/root"
    mkdir -p "$stage/root/etc/polkit-1/rules.d"
    cat > "$stage/root/etc/polkit-1/rules.d/49-checkpoints-test.rules" <<'RULE'
polkit.addRule(function(action, subject) {
    if (action.id == "io.github.jsunyermias.Checkpoints.admin" && subject.user == "tester")
        return polkit.Result.YES;
});
RULE
    ssh_vm 'sudo dnf install -y -q --setopt=install_weak_deps=False gtk4 libadwaita waypipe \
        adwaita-sans-fonts adwaita-mono-fonts adwaita-icon-theme dbus-daemon python3 polkit \
        btrfs-progs >/dev/null'
    tar -C "$stage" -c root | ssh_vm 'set -e; d=$(mktemp -d); tar -C "$d" -x
        sudo cp -R --remove-destination --no-preserve=ownership "$d/root/." /
        sudo mkdir -p /srv/ext/docs /srv/xfs/docs
        for v in ext xfs; do
            [ -e /srv/$v/docs/notes.txt ] || echo "first version" | sudo tee /srv/$v/docs/notes.txt >/dev/null
        done
        sudo chown -R tester: /srv/ext/docs /srv/xfs/docs
        rm -rf "$d"'
    echo Deployed
}

app() {
    local program=/usr/local/bin/snapper-gtk
    # The VM has no GPU: plain shared memory and software rendering
    "$WAYPIPE" --no-gpu ssh -i key -p "$PORT" -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null \
        -o LogLevel=ERROR tester@127.0.0.1 env GSK_RENDERER=cairo dbus-run-session -- "$program"
}

stop() {
    [[ -s vm.pid ]] || return 0
    local pid
    pid=$(cat vm.pid)
    [[ $pid =~ ^[0-9]+$ ]] || return 1
    if ! kill -0 "$pid" 2>/dev/null; then rm -f vm.pid; return 0; fi
    [[ $(readlink "/proc/$pid/cwd") == "$PWD" ]] && grep -aq 'qemu-system-x86_64' "/proc/$pid/cmdline" || {
        echo "Unexpected VM process. Check vm.pid." >&2; return 1;
    }
    ssh_vm sudo systemctl poweroff 2>/dev/null || true
    for _ in $(seq 30); do
        [ -f vm.pid ] && kill -0 "$(cat vm.pid)" 2>/dev/null || { rm -f vm.pid; return; }
        sleep 1
    done
    echo "The guest is still running" >&2; return 1
}

case "${1:-}" in
    create) create ;;
    start) start ;;
    ssh) shift; ssh_vm "$@" ;;
    deploy) deploy ;;
    app) app ;;
    stop) stop ;;
    destroy) stop; rm -rf disk.qcow2 lvm.qcow2 seed seed.iso serial.log key key.pub ;;
    *) sed -n '2,5p' "$0" >&2; exit 1 ;;
esac
