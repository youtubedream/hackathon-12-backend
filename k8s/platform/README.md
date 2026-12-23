# Cluster platform (not managed by ArgoCD)

Cluster-level settings that sit below ArgoCD. Applied by hand; kept here so the
cluster can be rebuilt.

## Talos machine config patches (`talos-patches/`)

Apply to every node (no reboot needed):

```sh
talosctl -n <node> patch machineconfig --mode=no-reboot --patch @talos-patches/<file>.yaml
```

| File | Why |
|---|---|
| `userns-sysctl.yaml` | Talos sets `user.max_user_namespaces=0`; lab pods run with `hostUsers: false`. |
| `no-flannel.yaml` | Flannel is replaced by Cilium (NetworkPolicy enforcement). |
| `no-controlplane-taint.yaml` | The three control-plane nodes also run workloads. A taint removed only with `kubectl` comes back after a node reboot. |

## Cilium (`cilium/values.yaml`)

Installed with Helm (kube-proxy kept, IPAM `kubernetes`, KubePrism endpoint):

```sh
helm repo add cilium https://helm.cilium.io/
helm upgrade --install cilium cilium/cilium --version 1.20.6 \
  --namespace kube-system -f cilium/values.yaml
```

Migrating a running cluster from Flannel: install Cilium, apply `no-flannel.yaml`,
delete the `kube-flannel` DaemonSet, restart workloads, then reboot nodes one at a
time to drop the old `flannel.1` and `cni0` interfaces.
