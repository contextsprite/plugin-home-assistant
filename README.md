# Home Assistant, a ContextSprite plugin

A person's home through their own Home Assistant: what is on, open,
running or how warm, by room, and switching things. It offers these tools
to the assistants and workflows the person shares it with: `status`,
which only reads, and `control`, which the box carries out only after
the person's yes.

It also listens to doorbells. It keeps one live connection open to Home
Assistant and brings in an item, `doorbell_ring`, the moment someone
rings. That someone was only seen at the door is never kept. Two tools go
with it: `door` says whether anyone was at the door in the last hours,
and says so plainly when the doorbell cannot tell; `door_picture` puts
the picture a Nest doorbell took of a ring on the box, for a notice to
the person. It answers with the picture's id, never the picture, and the
box keeps it a week. A doorbell is listened to when Home Assistant has it
as an event of the class `doorbell`, as it does for Nest. Google sends
these only with event notifications on in the Google Home app.

Nothing leaves the home network: the box asks Home Assistant directly,
at the address and with the long-lived access token the person gives.
Where people and devices are (positions, trackers) is never passed on,
nor anything else outside a short list of fields.

Every fifteen minutes it looks the house over by fixed rules and brings in
a `house_alert` when something seems off: a leak, smoke or gas (these at
once), a freezer or fridge that stays warm, a door or garage left open for
an hour, a window open while the heating runs, a battery at 10% or less.
Each is told once. The rules are about things only, never about who is
home. This is a help, not an alarm: a smoke detector must still be heard
by itself.

If Home Assistant runs on the same machine as the box and that machine
has a firewall, let the box's container in, or the plugin will say Home
Assistant could not be reached. With `ufw` and Docker's default network:

    sudo ufw allow in on docker0 to any port 8123 proto tcp

The address may also be one on your own VPN, such as a Tailscale name,
when the box is on that VPN.

    cargo test          # reading states, mapping actions to services
    rustup target add wasm32-wasip2
    ./build.sh          # out/home-assistant.wasm, out/home-assistant.json

A plugin is a WebAssembly component plus a manifest. The box runs it in a
sandbox: it reaches only what its manifest names, through the box. This
one names `home:{address_origin}`: the one address the person gives,
allowed without TLS, and only if it is on a home network. The interface
it is built against is in `wit/host.wit`, copied from
[contextsprite/hub](https://github.com/contextsprite/hub).
