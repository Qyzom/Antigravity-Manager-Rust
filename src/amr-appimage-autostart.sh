#!/bin/sh
# Shelly updates TryExec when replacing the versioned AppImage. Never evaluate Exec as shell code.
entry=$1
fallback=$2
image=
amr=false
while IFS= read -r line || [ -n "$line" ]; do
    case "$line" in
        '[Desktop Entry]') ;;
        '['*) break ;;
        X-AppImage-Name=AMR) amr=true ;;
        TryExec=/*) image=${line#TryExec=} ;;
    esac
done < "$entry" 2>/dev/null

case "$image" in
    *.[Aa]pp[Ii]mage)
        if [ "$amr" = true ] && [ -f "$image" ] && [ -x "$image" ]; then
            exec "$image" --start-minimized
        fi ;;
esac
exec "$fallback" --start-minimized
