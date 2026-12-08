# Home Assistant, a ContextSprite plugin

A person's home through their own Home Assistant: what is on, open,
running or how warm, by room, and switching things. It offers two tools
to the assistants and workflows the person shares it with: `status`,
which only reads, and `control`, which the box carries out only after
the person's yes.

Nothing leaves the home network: the box asks Home Assistant directly,
at the address and with the long-lived access token the person gives.
Where people and devices are (positions, trackers) is never passed on,
nor pictures or anything else outside a short list of fields.

    cargo test          # reading states, mapping actions to services
    rustup target add wasm32-wasip2
    ./build.sh          # out/home-assistant.wasm, out/home-assistant.json

A plugin is a WebAssembly component plus a manifest. The box runs it in a
sandbox: it reaches only what its manifest names, through the box. This
one names `home:{address_origin}`: the one address the person gives,
allowed without TLS, and only if it is on a home network. The interface
it is built against is in `wit/host.wit`, copied from
[contextsprite/hub](https://github.com/contextsprite/hub).
