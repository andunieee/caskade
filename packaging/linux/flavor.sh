# Sourced by the Linux packaging scripts. Sets the package name, application id, display name and
# Cargo feature flags for a network flavor. Usage: source packaging/linux/flavor.sh mainnet
network="${1:-mutinynet}"
case "$network" in
    mainnet)
        package=caskade
        app_id=dev.caskade.wallet
        display="Caskade"
        features=(--no-default-features --features mainnet)
        ;;
    mutinynet)
        package=caskade-mutinynet
        app_id=dev.caskade.wallet.mutinynet
        display="Caskade Mutinynet"
        features=(--features mutinynet)
        ;;
    *)
        echo "network must be mainnet or mutinynet, not \"$network\"" >&2
        exit 1
        ;;
esac
