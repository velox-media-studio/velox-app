import SwiftUI
import VeloxPlayer
#if os(iOS)
import UIKit
#else
import AppKit
#endif

extension PlayerPageState {
    /// From the button under the bar or a pinch: changes the fit and says so.
    func setFit(_ fit: PictureFit, _ model: PlayerModel, locale: Locale) {
        guard model.picture.general.fit != fit else { return }
        model.setPicture { $0.general.fit = fit }
        flash(PlayerHUD(icon: "aspectratio", text: L10n.string("picture.fit.\(fit.rawValue)", locale: locale, table: "Player")))
    }

    /// Only for the turn of the switch that has just been made.
    func sayIfNoBars(_ bars: PlayerBars, locale: Locale) {
        if barsNotice.heard(bars) { say(L10n.string("picture.crop.none", locale: locale, table: "Player")) }
    }

    func cycleFit(_ model: PlayerModel, locale: Locale) {
        setFit(model.picture.general.fit.next, model, locale: locale)
    }
}

/// Fit, shape, colour and decoding.
struct PlayerPicturePanel: View {
    let model: PlayerModel
    let page: PlayerPageState
    let locale: Locale
    /// Decoding beside the rest, on an iPad held upright.
    var columns = false

    /// Grows each time a slider comes to the middle, for the tap under the finger.
    @State private var snaps = 0
    @ScaledMetric private var nameWidth = 72.0
    @ScaledMetric private var valueWidth = 30.0

    private static let sliders: [(String, WritableKeyPath<PictureGeneral, Int>)] = [
        ("brightness", \.brightness), ("contrast", \.contrast), ("saturation", \.saturation),
        ("gamma", \.gamma), ("hue", \.hue),
    ]

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        if columns {
            PlayerColumns {
                fit
                shape
                colour
            } second: {
                decoding
                information
            }
        } else {
            fit
            shape
            colour
            decoding
            information
        }
    }

    private var information: some View {
        PlayerCard {
            Button {
                page.openInfo()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "info.circle").font(.system(size: 17))
                    Text(verbatim: text("picture.info")).playerFont(15, weight: .medium)
                }
                .frame(maxWidth: .infinity, minHeight: 46)
                .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle())
            .accessibilityIdentifier("playerFileInfo")
        }
    }

    private var fit: some View {
        PlayerSegments(
            titles: PictureFit.allCases.map { text("picture.fit.\($0.rawValue)") },
            identifiers: PictureFit.allCases.map { "playerFit-\($0.rawValue)" },
            selected: PictureFit.allCases.firstIndex(of: model.picture.general.fit) ?? 0
        ) { index in
            model.setPicture { $0.general.fit = PictureFit.allCases[index] }
        }
    }

    @ViewBuilder private var shape: some View {
        let shape = model.picture.shape
        PlayerHeading(text("picture.aspect"))
        PlayerCard {
            FlowLayout(spacing: 6) {
                ForEach(PictureAspect.allCases, id: \.self) { aspect in
                    PlayerPill(
                        title: aspectName(aspect), lit: shape.aspect == aspect,
                        identifier: "playerAspect-\(aspect.rawValue)", inset: 8
                    ) {
                        model.setPicture { $0.shape.aspect = aspect }
                    }
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        PlayerCard {
            PlayerToggleRow(
                title: text("picture.crop"), note: text("picture.crop.note"), identifier: "playerCropBars",
                isOn: Binding(
                    get: { model.picture.general.cropBars },
                    set: { on in
                        page.barsNotice.switched(on: on)
                        model.setPicture { $0.general.cropBars = on }
                        page.sayIfNoBars(model.bars, locale: locale)
                    }))
            PlayerLine()
            PlayerRow(title: text("picture.rotate")) {
                PlayerPill(
                    title: String(format: text("picture.degrees"), String(shape.rotation)), lit: false,
                    identifier: "playerRotate", icon: "rotate.right", label: text("picture.rotatePicture")
                ) {
                    model.setPicture { $0.shape.turn() }
                }
            }
        }
    }

    private func aspectName(_ aspect: PictureAspect) -> String {
        switch aspect {
        case .auto: text("picture.aspect.auto")
        case .wide: "16:9"
        case .classic: "4:3"
        case .cinema: "21:9"
        case .flat: "1.85"
        }
    }

    @ViewBuilder private var colour: some View {
        let changed = model.picture.general.hasColourChanges
        PlayerHeading(title: text("picture.colour")) {
            Button {
                model.setPicture { $0.general.resetColour() }
            } label: {
                Text(verbatim: text("picture.reset"))
                    .playerFont(13, weight: .semibold)
                    .foregroundStyle(changed ? VeloxPalette.dark.lampText : VeloxPalette.dark.dimText)
                    .padding(.horizontal, 6)
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(PlayerPressStyle())
            .disabled(!changed)
            .accessibilityIdentifier("playerColourReset")
        }
        PlayerCard {
            ForEach(Self.sliders, id: \.0) { name, path in
                slider(name, path)
            }
        }
        .sensoryFeedback(.impact(weight: .light), trigger: snaps)
    }

    private func slider(_ name: String, _ path: WritableKeyPath<PictureGeneral, Int>) -> some View {
        let value = model.picture.general[keyPath: path]
        let title = text("picture.\(name)")
        return HStack(spacing: 8) {
            Text(verbatim: title)
                .playerFont(14)
                .lineLimit(1)
                .minimumScaleFactor(0.7)
                .frame(width: nameWidth, alignment: .leading)
                .accessibilityHidden(true)
            PlayerTrackSlider(
                value: PictureRules.share(of: value), label: title, valueText: "\(value)",
                // Past the pull of the middle, so VoiceOver can leave it.
                step: 0.05, origin: 0.5, minimumDrag: 8
            ) { share in
                let wanted = PictureRules.value(atShare: share)
                if wanted == 0, model.picture.general[keyPath: path] != 0 { snaps += 1 }
                model.setPicture { $0.general[keyPath: path] = wanted }
            }
            .accessibilityIdentifier("playerColour-\(name)")
            Text(verbatim: "\(value)")
                .playerFont(13)
                .monospacedDigit()
                .foregroundStyle(VeloxPalette.dark.secondaryText)
                .frame(minWidth: valueWidth, alignment: .trailing)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, 14)
        .frame(minHeight: 46)
    }

    /// Whether the screen shows more than SDR can.
    private var screenTakesHDR: Bool {
        #if os(iOS)
        let screen = UIApplication.shared.connectedScenes.lazy.compactMap { $0 as? UIWindowScene }.first?.screen
        return (screen?.potentialEDRHeadroom ?? 1) > 1
        #else
        let screen = NSApp.keyWindow?.screen ?? NSScreen.main
        return (screen?.maximumPotentialExtendedDynamicRangeColorComponentValue ?? 1) > 1
        #endif
    }

    @ViewBuilder private var decoding: some View {
        let general = model.picture.general
        PlayerHeading(text("picture.decoding"))
        PlayerCard {
            if screenTakesHDR {
                PlayerChoicesRow(
                    title: text("picture.hdr"), titles: [text("picture.hdr.direct"), text("picture.hdr.sdr")],
                    identifiers: ["playerHDR-direct", "playerHDR-sdr"], selected: general.hdrPassthrough ? 0 : 1
                ) { index in
                    model.setPicture { $0.general.hdrPassthrough = index == 0 }
                }
                PlayerLine()
            }
            PlayerChoicesRow(
                title: text("picture.deinterlace"),
                titles: PictureDeinterlace.allCases.map { text("picture.deinterlace.\($0.rawValue)") },
                identifiers: PictureDeinterlace.allCases.map { "playerDeinterlace-\($0.rawValue)" },
                selected: PictureDeinterlace.allCases.firstIndex(of: general.deinterlace) ?? 0
            ) { index in
                model.setPicture { $0.general.deinterlace = PictureDeinterlace.allCases[index] }
            }
            PlayerLine()
            PlayerToggleRow(
                title: text("picture.hardware"), note: text("picture.hardware.note"),
                identifier: "playerHardwareDecoding",
                isOn: Binding(
                    get: { model.picture.general.hardwareDecoding },
                    set: { on in model.setPicture { $0.general.hardwareDecoding = on } }))
        }
    }
}
