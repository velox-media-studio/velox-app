// The network share form. The connect button is its own view so the sheet can
// keep it above the keyboard.
import SwiftUI

struct AddSourceFormView: View {
    @Bindable var model: SourceSetupModel
    var focus: FocusState<SetupField?>.Binding
    /// The button is pinned outside the scrolled content.
    let pinsButton: Bool

    @State private var showsPassword = false
    @Environment(\.addSourceStrings) private var strings
    @SheetStyle private var style

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if model.editing == nil { kinds.padding(.bottom, 16) }
            VStack(alignment: .leading, spacing: 0) {
                address.padding(.bottom, 12)
                username.padding(.bottom, 12)
                password.padding(.bottom, 12)
                if model.editing == nil, !model.kind.isMediaServer { checkOnOpen.padding(.bottom, 14) }
            }
            .disabled(model.isConnecting)
            Text(verbatim: strings(model.kind.isMediaServer ? "server.note" : "keychain.note"))
                .addSourceNote(style)
                .padding(.bottom, 16)
            if let problem = model.problem, problem.field == .general {
                message(problem).padding(.bottom, 12)
            }
            if !pinsButton {
                AddSourceConnectButton(model: model, focus: focus)
            }
        }
    }

    private var kinds: some View {
        HStack(spacing: 0) {
            ForEach(model.kind.isMediaServer ? SourceSetupRules.serverKinds : SourceSetupRules.shareKinds, id: \.self) { kind in
                let selected = model.kind == kind
                Button {
                    model.kind = kind
                } label: {
                    Text(verbatim: SourceSetupStrings.kindName(kind))
                        .sourceFont(14, .medium)
                        .foregroundStyle(selected ? style.palette.text : style.palette.secondaryText)
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .background(
                            selected ? style.palette.segmentSelected : .clear,
                            in: RoundedRectangle(cornerRadius: style.compact ? 22 : 11, style: .circular)
                        )
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .accessibilityIdentifier("addKind-\(kind.rawValue)")
            }
        }
        .padding(3)
        .background(
            style.palette.segmentBackground,
            in: RoundedRectangle(cornerRadius: style.compact ? 25 : 14, style: .circular))
        .disabled(model.isConnecting)
    }

    // MARK: Fields

    private var address: some View {
        field(.address, label: strings(model.kind.isMediaServer ? "server.address" : "address"), identifier: "addAddress") { marks in
            TextField(
                "", text: $model.address, prompt: prompt(strings.addressExample(model.kind))
            )
            .addressInput()
            .modifier(marks)
            .submitLabel(.next)
            .onSubmit { focus.wrappedValue = .username }
        } below: {
            if model.warnsUnencrypted {
                Text(verbatim: strings("unencrypted"))
                    .addSourceNote(style, color: style.palette.lampText)
                    .accessibilityIdentifier("addUnencrypted")
            }
        }
    }

    private var username: some View {
        field(.username, label: strings("username"), identifier: "addUsername") { marks in
            TextField(
                "", text: $model.username,
                prompt: model.kind.isMediaServer
                    ? nil : prompt(strings(model.kind == .smb ? "username.smb" : "username.webdav"))
            )
            .plainInput()
            .contentKind(.username)
            .modifier(marks)
            .submitLabel(.next)
            .onSubmit { focus.wrappedValue = .password }
        } below: {
        }
    }

    private var password: some View {
        field(.password, label: strings("password"), identifier: "addPassword") { marks in
            HStack(spacing: 4) {
                Group {
                    if showsPassword {
                        TextField("", text: $model.password, prompt: passwordPrompt)
                    } else {
                        SecureField("", text: $model.password, prompt: passwordPrompt)
                    }
                }
                .plainInput()
                .contentKind(.password)
                .modifier(marks)
                .submitLabel(.go)
                .onSubmit {
                    focus.wrappedValue = nil
                    model.connect()
                }
                Button {
                    showsPassword.toggle()
                } label: {
                    Image(systemName: showsPassword ? "eye.slash" : "eye")
                        .font(.system(size: 16))
                        .foregroundStyle(style.palette.dimText)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text(verbatim: strings(showsPassword ? "password.hide" : "password.show")))
                .padding(.trailing, -12)
            }
        } below: {
        }
    }

    private var passwordPrompt: Text? {
        if model.editing != nil { return prompt(SettingsStrings(locale: strings.locale)("connection.keepPassword")) }
        return model.kind.isMediaServer ? prompt(strings("server.password.optional")) : nil
    }

    private func prompt(_ text: String) -> Text {
        Text(verbatim: text).foregroundStyle(style.palette.faintText)
    }

    private func field<Input: View, Below: View>(
        _ kind: SetupField, label: String, identifier: String,
        @ViewBuilder input: (FieldMarks) -> Input, @ViewBuilder below: () -> Below
    ) -> some View {
        let problem = model.problem.flatMap { $0.field == kind ? $0 : nil }
        let shape = RoundedRectangle(cornerRadius: style.fieldRadius, style: .circular)
        return VStack(alignment: .leading, spacing: 6) {
            Text(verbatim: label).addSourceNote(style).accessibilityHidden(true)
            input(FieldMarks(
                focus: focus, field: kind, label: label,
                error: problem.map { strings.message($0) } ?? "", identifier: identifier
            ))
                .textFieldStyle(.plain)
                .sourceFont(16)
                .foregroundStyle(style.palette.text)
                .padding(.horizontal, 18)
                .frame(minHeight: 50)
                .background(style.cardFill, in: shape)
                .overlay {
                    if focus.wrappedValue == kind {
                        shape.strokeBorder(style.palette.lampFill, lineWidth: 2)
                    } else if problem != nil {
                        shape.strokeBorder(style.danger, lineWidth: 1)
                    } else if style.palette.isLight {
                        shape.strokeBorder(style.palette.hairline, lineWidth: 0.5)
                    }
                }
                .contentShape(Rectangle())
                .onTapGesture { focus.wrappedValue = kind }
            if let problem { message(problem) }
            below()
        }
        .id(kind)
    }

    private func message(_ problem: SetupProblem) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(verbatim: strings.message(problem))
                .addSourceNote(style, color: style.danger)
                .accessibilityIdentifier("addError")
            if case .noLocalNetwork = problem {
                Button(strings("localNetwork.open")) { LocalNetworkSettings.open() }
                    .buttonStyle(AddSourceButtonStyle(kind: .quiet, fills: false))
                    .padding(.top, 8)
                    .accessibilityIdentifier("addOpenSettings")
            }
            if case .addressChanged = problem {
                Button(strings("error.useNewAddress")) { model.useNewAddress() }
                    .buttonStyle(AddSourceButtonStyle(kind: .quiet, fills: false))
                    .padding(.top, 8)
                    .accessibilityIdentifier("addUseNewAddress")
            }
            if case .alreadyAdded = problem {
                Button(strings("error.showExisting")) { model.showExisting() }
                    .buttonStyle(AddSourceButtonStyle(kind: .quiet, fills: false))
                    .padding(.top, 8)
                    .accessibilityIdentifier("addShowExisting")
            }
        }
    }

    private var checkOnOpen: some View {
        Toggle(isOn: $model.checkOnOpen) {
            Text(verbatim: strings("checkOnOpen"))
                .sourceFont(15, .medium)
                .foregroundStyle(style.palette.text)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .toggleStyle(AddSourceSwitchStyle())
        .accessibilityIdentifier("addCheckOnOpen")
    }
}

/// "Connect", or the spinner and "Cancel" while connecting.
struct AddSourceConnectButton: View {
    let model: SourceSetupModel
    var focus: FocusState<SetupField?>.Binding
    @Environment(\.addSourceStrings) private var strings
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        if model.isConnecting {
            let layout = typeSize.isAccessibilitySize
                ? AnyLayout(VStackLayout(spacing: 10)) : AnyLayout(HStackLayout(spacing: 10))
            layout {
                Button {
                } label: {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(verbatim: strings(model.kind.isMediaServer ? "signingIn" : "connecting"))
                    }
                }
                .buttonStyle(AddSourceButtonStyle())
                .disabled(true)
                .accessibilityIdentifier("addConnecting")
                Button(strings("cancel")) { model.cancelConnect() }
                    .buttonStyle(AddSourceButtonStyle(kind: .quiet, fills: typeSize.isAccessibilitySize))
                    .accessibilityIdentifier("addCancel")
            }
        } else {
            Button(model.editing == nil ? strings(model.kind.isMediaServer ? "signIn" : "connect") : SettingsStrings(locale: strings.locale)("connection.save")) {
                focus.wrappedValue = nil
                model.connect()
            }
            .buttonStyle(AddSourceButtonStyle())
            .disabled(!model.canConnect)
            .accessibilityIdentifier("addConnect")
        }
    }
}

/// Focus and the spoken name go on the text field itself, so that they do not
/// spread to a button beside it.
private struct FieldMarks: ViewModifier {
    let focus: FocusState<SetupField?>.Binding
    let field: SetupField
    let label: String
    /// Read with the field it belongs to.
    let error: String
    let identifier: String

    func body(content: Content) -> some View {
        content
            .focused(focus, equals: field)
            .accessibilityLabel(Text(verbatim: label))
            .accessibilityHint(Text(verbatim: error))
            .accessibilityIdentifier(identifier)
    }
}

/// What the system can fill in.
private enum FieldContent { case username, password }

private extension View {
    func contentKind(_ kind: FieldContent) -> some View {
        #if os(iOS)
        textContentType(kind == .username ? .username : .password)
        #else
        textContentType(kind == .username ? NSTextContentType.username : .password)
        #endif
    }

    /// No capitals and no corrections: these are exact strings.
    func plainInput() -> some View {
        #if os(iOS)
        textInputAutocapitalization(.never).autocorrectionDisabled()
        #else
        autocorrectionDisabled()
        #endif
    }

    func addressInput() -> some View {
        #if os(iOS)
        plainInput().keyboardType(.URL)
        #else
        plainInput()
        #endif
    }
}
