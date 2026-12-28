# android/core-abilities/src/main/kotlin/org/openplay/core/abilities

The ability set, the grants and the consent prompt, and the interfaces for the OS services an ability needs.

- `Abilities.kt`: Grants and the ability consent prompt: `Grant`, `ConsentPrompt`, the request and answer results, `RememberedDevices`, and the `Abilities` class that holds them.
- `Ability.kt`: The `Ability` enum with its wire names, the `Scope` of a grant, and the ability an `AbilityMessage` names.
- `Platform.kt`: One small interface per OS service an ability needs (opening a link, the clipboard, notifications, input, a virtual display), with `Notice`, `InputEvent` and `ServiceException`.

For status and usage see [android/core-abilities/README.md](../../../../../../../README.md), and for the whole app [android/README.md](../../../../../../../../README.md).
