#!/bin/bash

[[ -z "$VM_UUID" ]] && {
  echo "Environment variable VM_UUID is not set."
  exit 1
}
source "/etc/detee/daemon/vms/$VM_UUID"

mandatory_vars=("KERNEL" "INITRD" "PARAMS" "CPU_TYPE" \
  "VCPUS" "MEMORY" "MAX_MEMORY" "DISK")
for var in "${mandatory_vars[@]}"; do
  if [ -z "${!var}" ]; then
    echo "Environment variable $var is not set."
    exit 1
  fi
done

interfaces=$(env | grep -oE '^NETWORK_INTERFACE_[0-9]*')
nat_configured="false"
vtap_fd_counter=3
while read -r interface; do

  interface_type="$( echo ${!interface} | cut -d '_' -f1 )"

  if [[ "$interface_type" == "macvtap" || "$interface_type" == "ipvtap" ]]; then
    interface_device="$( echo ${!interface} | cut -d '_' -f2 )"
    interface_name="$( echo ${!interface} | cut -d '_' -f3 )"
    if [[ "$interface_type" == "macvtap" ]]; then
      ip link add link $interface_device name $interface_name type $interface_type mode bridge
    else 
      ip link add link $interface_device name $interface_name type $interface_type
    fi
    ip link set $interface_name up
    ip link set $interface_name promisc on

    vtap_index="$(cat /sys/class/net/${interface_name}/ifindex)"
    vtap_addr="$(cat /sys/class/net/${interface_name}/address)"

    fd_number=$vtap_fd_counter
    exec {fd_number}<> /dev/tap${vtap_index}
    qemu_device_params="-netdev tap,id=hostnet1,fd=${fd_number} -device virtio-net-pci,netdev=hostnet1,mac=${vtap_addr},romfile="
    ((vtap_fd_counter++))
  fi

  if [[ "$interface_type" == "NAT" && "$nat_configured" == "false" ]]; then 
    ports=""
    nat_configured="true"
    for port_pair in "$NAT_PORT_FW"; do
      host_port="$( echo $port_pair | cut -d ':' -f1 )"
      guest_port="$( echo $port_pair | cut -d ':' -f2 )"
      ports+=",hostfwd=tcp::${host_port}-:${guest_port}"
    done
    qemu_device_params="-netdev user,id=vmnic${ports}"
    qemu_device_params+=" -device virtio-net-pci,netdev=vmnic,romfile="
  fi

  # TODO: also handle bridge device (when IPs are public, but the host is the gateway)

done <<< "$( echo "$interfaces" )"

vm_disk="/root/dtrfs/arch-1-ghe0.qcow2"

qemu-system-x86_64 $qemu_device_params \
    -enable-kvm -cpu $CPU_TYPE -vga none \
    -machine q35,confidential-guest-support=sev0,memory-backend=ram1 \
    -smp $VCPUS,maxcpus=$VCPUS \
    -m $MEMORY,slots=5,maxmem=$MAX_MEMORY \
    -no-reboot -bios /usr/share/edk2/ovmf/OVMF.amdsev.fd \
    -drive file=${DISK},if=none,id=disk0,format=qcow2 \
    -device virtio-blk-pci,drive=disk0 \
    -object memory-backend-memfd,id=ram1,size=$MEMORY,share=true,prealloc=false \
    -object sev-snp-guest,id=sev0,cbitpos=51,reduced-phys-bits=1,kernel-hashes=on \
    -kernel $KERNEL -append "$PARAMS" -initrd $INITRD \
    -nographic -monitor pty -serial mon:stdio -monitor unix:monitor,server,nowait
