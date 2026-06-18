# js-controller-Test-Image (WIP-Geruest) fuer das isolierte Harness.
#
# Bootet einen FRISCH initialisierten ioBroker-js-controller, der AUSSCHLIESSLICH
# auf den RESP-Shim zeigt (objects/states.type=redis, host=resp-shim, port=63790)
# — niemals auf die produktive DB.
#
# STATUS: Geruest. Der vollstaendige Boot setzt voraus, dass der Shim die
# Objects-View-Kommandos (filter/script/programs/variables/custom als evalsha-
# Aequivalente bzw. die lua-v4-no-sets/v3-Fallback-Semantik) sowie SCRIPT/SCAN/
# EXISTS beantwortet (siehe Bericht docs/report/).
FROM node:22-bookworm-slim

# js-controller wird zur Laufzeit aus dem read-only Referenz-Mount oder via npm
# bereitgestellt; hier nur die prod-sichere iobroker.json-Verdrahtung.
WORKDIR /opt/iobroker

# Diese ENV werden vom entrypoint in iobroker.json geschrieben (Domain-/Netz-
# Isolation kommt aus dem Compose: internes Netz, Domain 142).
ENV IOB_OBJECTS_HOST=resp-shim \
    IOB_OBJECTS_PORT=63790 \
    IOB_STATES_HOST=resp-shim \
    IOB_STATES_PORT=63790

# Platzhalter-Entrypoint bis die Objects-View-Unterstuetzung im Shim steht.
CMD ["node", "-e", "console.log('js-controller-test Geruest: wartet auf Objects-View-Support im Shim (Phase 0).')"]
