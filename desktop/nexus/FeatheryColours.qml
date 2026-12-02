pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Layouts
import Quickshell
import Quickshell.Io
import Caelestia.Config
import qs.components
import qs.components.controls
import qs.services
import qs.utils
import qs.modules.nexus.common

PageBase {
    id: root

    readonly property string tool: `${Paths.home}/.local/bin/feathery`
    readonly property var defaults: ({
            mode: "dynamic",
            variant: "auto",
            lightDark: "auto",
            multicolor: true,
            customSeed: "#7c5cff"
        })
    readonly property var swatchKeys: ["primary", "secondary", "tertiary", "primaryContainer", "surfaceContainer", "surface", "onSurface", "error"]
    readonly property var presetSeeds: ["#7c5cff", "#3a7bd5", "#00a6a6", "#2ecc71", "#f4b400", "#ff7a3d", "#e5484d", "#d6409f"]

    property var saved: defaults
    property var pending: defaults
    property var previewColours: ({})
    property string previewInfo
    property string status
    readonly property bool dirty: JSON.stringify(pending) !== JSON.stringify(saved)
    readonly property bool multicolorApplies: pending.mode !== "custom" && (pending.variant === "auto" || pending.variant === "content")

    readonly property list<MenuItem> modeItems: [
        MenuItem {
            text: qsTr("Wallpaper (dynamic)")
            icon: "wallpaper"
            value: "dynamic"
        },
        MenuItem {
            text: qsTr("Fixed")
            icon: "lock"
            value: "fixed"
        },
        MenuItem {
            text: qsTr("Custom colour")
            icon: "colorize"
            value: "custom"
        }
    ]
    readonly property list<MenuItem> variantItems: [
        MenuItem { text: qsTr("Automatic"); icon: "auto_awesome"; value: "auto" },
        MenuItem { text: qsTr("Tonal"); icon: "palette"; value: "tonalspot" },
        MenuItem { text: qsTr("Vibrant"); icon: "palette"; value: "vibrant" },
        MenuItem { text: qsTr("Expressive"); icon: "palette"; value: "expressive" },
        MenuItem { text: qsTr("Content"); icon: "palette"; value: "content" },
        MenuItem { text: qsTr("Fidelity"); icon: "palette"; value: "fidelity" },
        MenuItem { text: qsTr("Fruit salad"); icon: "palette"; value: "fruitsalad" },
        MenuItem { text: qsTr("Rainbow"); icon: "palette"; value: "rainbow" },
        MenuItem { text: qsTr("Neutral"); icon: "palette"; value: "neutral" },
        MenuItem { text: qsTr("Monochrome"); icon: "palette"; value: "monochrome" }
    ]
    readonly property list<MenuItem> lightDarkItems: [
        MenuItem { text: qsTr("From the wallpaper"); icon: "brightness_auto"; value: "auto" },
        MenuItem { text: qsTr("Light"); icon: "light_mode"; value: "light" },
        MenuItem { text: qsTr("Dark"); icon: "dark_mode"; value: "dark" }
    ]

    function load(text: string): void {
        let p = {};
        try {
            p = JSON.parse(text).palette || {};
        } catch (e) {
            p = {};
        }
        const s = Object.assign({}, defaults, p);
        saved = s;
        pending = Object.assign({}, s);
        requestPreview();
    }

    function setPending(key: string, value: var): void {
        const p = Object.assign({}, pending);
        p[key] = value;
        pending = p;
        requestPreview();
    }

    function toolArgs(verb: string): list<string> {
        return [tool, "palette", verb, `mode=${pending.mode}`, `variant=${pending.variant}`, `lightDark=${pending.lightDark}`, `multicolor=${pending.multicolor}`, `customSeed=${pending.customSeed}`];
    }

    function requestPreview(): void {
        previewTimer.restart();
    }

    function hex(name: string): color {
        const v = previewColours[name];
        return v ? `#${v}` : "transparent";
    }

    title: qsTr("Colours")

    ColumnLayout {
        anchors.horizontalCenter: parent.horizontalCenter
        anchors.top: parent.top
        width: root.cappedWidth
        spacing: Tokens.spacing.extraSmall / 2

        
        FileView {
            path: `${Paths.home}/.config/featheryone/settings.json`
            watchChanges: true
            printErrors: false
            onFileChanged: reload()
            onLoaded: root.load(text())
            onLoadFailed: root.load("{}")
        }

        Timer {
            id: previewTimer

            interval: 250
            onTriggered: {
                previewProc.running = false;
                previewProc.command = root.toolArgs("preview");
                previewProc.running = true;
            }
        }

        Process {
            id: previewProc

            stdout: StdioCollector {
                onStreamFinished: {
                    try {
                        const d = JSON.parse(text);
                        root.previewColours = d.colours;
                        root.previewInfo = `${d.variant} · ${d.mode === "light" ? qsTr("light") : qsTr("dark")}`;
                    } catch (e) {
                        root.previewInfo = qsTr("preview unavailable");
                    }
                }
            }
        }

        Process {
            id: applyProc

            onExited: code => root.status = code === 0 ? qsTr("Applied. The palette changes across the system in a few seconds.") : qsTr("Could not apply (run `feathery settings get` in the terminal).")
        }

        SectionHeader {
            first: true
            text: qsTr("Preview")
        }

        ConnectedRect {
            first: true
            last: true
            Layout.fillWidth: true
            implicitHeight: previewCol.implicitHeight + Tokens.padding.large * 2

            ColumnLayout {
                id: previewCol

                anchors.fill: parent
                anchors.margins: Tokens.padding.large
                anchors.leftMargin: Tokens.padding.largeIncreased
                anchors.rightMargin: Tokens.padding.largeIncreased
                spacing: Tokens.spacing.medium

                SwatchRow {
                    title: qsTr("Currently applied")
                    subtitle: Colours.light ? qsTr("light") : qsTr("dark")
                    swatches: [Colours.palette.m3primary, Colours.palette.m3secondary, Colours.palette.m3tertiary, Colours.palette.m3primaryContainer, Colours.palette.m3surfaceContainer, Colours.palette.m3surface, Colours.palette.m3onSurface, Colours.palette.m3error]
                }

                SwatchRow {
                    visible: root.dirty
                    title: qsTr("With these options")
                    subtitle: previewProc.running ? qsTr("calculating…") : root.previewInfo
                    swatches: root.swatchKeys.map(k => root.hex(k))
                }
            }
        }

        SectionHeader {
            text: qsTr("Source")
        }

        SelectRow {
            first: true
            last: root.pending.mode !== "custom"
            label: qsTr("Where the colours come from")
            subtext: ({
                    dynamic: qsTr("They follow the Waywallen wallpaper"),
                    fixed: qsTr("Changing the wallpaper no longer changes the colours"),
                    custom: qsTr("Generated from a colour of your own")
                })[root.pending.mode] ?? ""
            menuItems: root.modeItems
            active: root.modeItems.find(i => i.value === root.pending.mode) ?? root.modeItems[0]
            onSelected: item => root.setPending("mode", item.value)
        }

        TextFieldRow {
            visible: root.pending.mode === "custom"
            label: qsTr("Accent colour")
            subtext: qsTr("Hexadecimal, for example #3a7bd5")
            value: root.pending.customSeed
            smallField: true
            onEditingFinished: v => {
                const t = v.trim().toLowerCase();
                if (/^#?[0-9a-f]{6}$/.test(t))
                    root.setPending("customSeed", t.startsWith("#") ? t : `#${t}`);
            }
        }

        ConnectedRect {
            visible: root.pending.mode === "custom"
            last: true
            Layout.fillWidth: true
            implicitHeight: presetFlow.implicitHeight + Tokens.padding.medium * 2

            Flow {
                id: presetFlow

                anchors.fill: parent
                anchors.margins: Tokens.padding.medium
                anchors.leftMargin: Tokens.padding.largeIncreased
                spacing: Tokens.spacing.small

                Repeater {
                    model: root.presetSeeds

                    StyledRect {
                        id: preset

                        required property string modelData

                        implicitWidth: 34
                        implicitHeight: 34
                        radius: Tokens.rounding.full
                        color: modelData
                        border.width: root.pending.customSeed === modelData ? 3 : 0
                        border.color: Colours.palette.m3onSurface

                        MouseArea {
                            anchors.fill: parent
                            cursorShape: Qt.PointingHandCursor
                            onClicked: root.setPending("customSeed", preset.modelData)
                        }
                    }
                }
            }
        }

        SectionHeader {
            text: qsTr("Style")
        }

        SelectRow {
            first: true
            label: qsTr("Variant")
            subtext: root.pending.variant === "auto" ? qsTr("Content for colourful wallpapers, neutral for near-grey ones") : qsTr("A fixed Material You variant")
            menuItems: root.variantItems
            active: root.variantItems.find(i => i.value === root.pending.variant) ?? root.variantItems[0]
            onSelected: item => root.setPending("variant", item.value)
        }

        SelectRow {
            label: qsTr("Light or dark")
            subtext: root.pending.lightDark === "auto" ? qsTr("Decided by the wallpaper brightness") : qsTr("Always like this, whatever the wallpaper")
            menuItems: root.lightDarkItems
            active: root.lightDarkItems.find(i => i.value === root.pending.lightDark) ?? root.lightDarkItems[0]
            onSelected: item => root.setPending("lightDark", item.value)
        }

        ToggleRow {
            Layout.topMargin: Tokens.spacing.extraSmall / 2 - parent.spacing

            last: true
            enabled: root.multicolorApplies
            opacity: enabled ? 1 : 0.5
            text: qsTr("Multicolour")
            subtext: root.multicolorApplies ? qsTr("Secondary and tertiary come from the other wallpaper accents") : qsTr("Only applies to the automatic/content variant, without a custom colour")
            checked: root.pending.multicolor
            onToggled: root.setPending("multicolor", checked)
        }

        RowLayout {
            Layout.fillWidth: true
            Layout.topMargin: Tokens.spacing.large
            spacing: Tokens.spacing.small

            StyledText {
                Layout.fillWidth: true
                text: root.status
                color: Colours.palette.m3outline
                font: Tokens.font.label.small
                wrapMode: Text.WordWrap
            }

            IconTextButton {
                icon: "restart_alt"
                text: qsTr("Default")
                type: IconTextButton.Text
                horizontalPadding: Tokens.padding.large
                verticalPadding: Tokens.padding.medium
                disabled: JSON.stringify(root.pending) === JSON.stringify(root.defaults)
                onClicked: {
                    root.pending = Object.assign({}, root.defaults);
                    root.requestPreview();
                }
            }

            IconTextButton {
                icon: "check"
                text: qsTr("Apply")
                isRound: true
                type: IconTextButton.Filled
                horizontalPadding: Tokens.padding.extraLarge
                verticalPadding: Tokens.padding.medium
                disabled: !root.dirty || applyProc.running
                onClicked: {
                    root.status = qsTr("Applying…");
                    applyProc.command = root.toolArgs("apply");
                    applyProc.running = true;
                }
            }
        }

        StyledText {
            Layout.fillWidth: true
            Layout.topMargin: Tokens.spacing.medium
            text: qsTr("The wallpaper picker and the “Dark theme” switch on the Wallpaper & style page only last until the next wallpaper change; the options here stay saved and apply across the whole system.")
            color: Colours.palette.m3outline
            font: Tokens.font.label.small
            wrapMode: Text.WordWrap
        }
    }

    component SwatchRow: ColumnLayout {
        id: swatchRow

        property string title
        property string subtitle
        property var swatches: []

        Layout.fillWidth: true
        spacing: Tokens.spacing.small

        RowLayout {
            Layout.fillWidth: true

            StyledText {
                text: swatchRow.title
                font: Tokens.font.body.small
            }

            StyledText {
                Layout.fillWidth: true
                horizontalAlignment: Text.AlignRight
                text: swatchRow.subtitle
                color: Colours.palette.m3outline
                font: Tokens.font.label.small
            }
        }

        RowLayout {
            Layout.fillWidth: true
            spacing: Tokens.spacing.small

            Repeater {
                model: swatchRow.swatches

                StyledRect {
                    required property color modelData

                    Layout.fillWidth: true
                    implicitHeight: 40
                    radius: Tokens.rounding.medium
                    color: modelData
                    border.width: 1
                    border.color: Qt.alpha(Colours.palette.m3outline, 0.35)
                }
            }
        }
    }
}
