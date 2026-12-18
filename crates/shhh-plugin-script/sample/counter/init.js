// A sample Shhh script plugin. Each key under `drawers`, `commands` and `tools` matches an id
// declared under `contributes` in plugin.json.
const ui = require("@rune/ui");

let count = 0;

module.exports = {
    drawers: {
        counter(view) {
            return ui.col({ pad: 16, gap: 8 }, [
                ui.text(`Pressed ${count} times`),
                ui.row(
                    {
                        key: "inc", px: 10, py: 4, radius: 6, fill: "control-off",
                        onPress() { count += 1; },
                    },
                    ["Press"],
                ),
            ]);
        },
    },
    commands: {
        reset() { count = 0; },
    },
    tools: {
        count(input) { return { count }; },
    },
};
