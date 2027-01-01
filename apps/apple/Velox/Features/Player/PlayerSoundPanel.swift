import SwiftUI
import VeloxPlayer

/// Audio tracks, delay, boost, night mode and the equalizer.
struct PlayerSoundPanel: View {
    let model: PlayerModel
    let page: PlayerPageState
    let locale: Locale
    /// The equalizer beside the rest, on an iPad held upright.
    var columns = false

    private func text(_ key: String) -> String { L10n.string(key, locale: locale, table: "Player") }

    var body: some View {
        if columns {
            PlayerColumns {
                tracks
                levels
            } second: {
                equalizer
            }
        } else {
            tracks
            levels
            equalizer
        }
    }

    @ViewBuilder private var tracks: some View {
        let tracks = model.tracks.filter { $0.type == .audio }
        PlayerHeading(text("audio.tracks"))
        PlayerCard {
            ForEach(Array(tracks.enumerated()), id: \.element.id) { index, track in
                if index > 0 { PlayerLine() }
                let row = PlayerTrackNames.audio(.init(track), locale: locale)
                PlayerChoice(name: row.name, detail: row.detail, chosen: model.activeAudioTrackId == track.id) {
                    model.selectAudioTrack(track.id)
                }
                .accessibilityIdentifier("playerAudioTrack")
            }
            if !tracks.isEmpty { PlayerLine() }
            PlayerAddRow(title: text("audio.add"), identifier: "playerAddAudio") { page.pick(.audio) }
        }
    }

    private var levels: some View {
        PlayerCard {
            PlayerDelayRow(
                title: text("delay.audio"), milliseconds: model.audioDelayMs, identifier: "playerAudioDelay",
                locale: locale
            ) { model.setAudioDelay($0) }
            PlayerLine()
            PlayerValueRow(
                title: text("sound.boost"), share: SoundRules.share(ofBoost: model.sound.boost),
                value: (Double(model.sound.boost) / 100).formatted(.percent.locale(locale)),
                step: Double(SoundRules.boostStep) / Double(SoundRules.boost.count - 1),
                identifier: "playerBoost"
            ) { share in
                model.setSound { $0.boost = SoundRules.boost(atShare: share) }
            }
            PlayerLine()
            PlayerToggleRow(
                title: text("sound.night"), note: text("sound.night.note"), identifier: "playerNightMode",
                isOn: Binding(get: { model.sound.night }, set: { on in model.setSound { $0.night = on } }))
        }
    }

    @ViewBuilder private var equalizer: some View {
        PlayerHeading(text("eq.title"))
        PlayerCard {
            let chosen = SoundRules.preset(of: model.sound.equalizer)
            FlowLayout(spacing: 6) {
                ForEach(EqualizerPreset.allCases, id: \.self) { preset in
                    PlayerPill(
                        title: text("eq.preset.\(preset.rawValue)"), lit: chosen == preset,
                        identifier: "playerEq-\(preset.rawValue)"
                    ) {
                        model.setSound { $0.equalizer = preset.gains }
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            PlayerEqualizer(gains: model.sound.equalizer, locale: locale) { gains in
                model.setSound { $0.equalizer = gains }
            }
        }
    }
}
