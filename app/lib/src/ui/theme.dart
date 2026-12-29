import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

/// Surfaces are pure gray on purpose: a tinted frame would change how the
/// colors in a photo look.
abstract final class Tone {
  static const canvas = Color(0xFF111111);
  static const page = Color(0xFF181818);
  static const panel = Color(0xFF202020);
  static const raised = Color(0xFF2C2C2C);
  static const line = Color(0xFF3A3A3A);
  static const text = Color(0xFFF2F2F2);
  static const quiet = Color(0xFFA8A8A8);
  static const accent = Color(0xFFFF8A66);
  static const warning = Color(0xFFFFC857);
  static const error = Color(0xFFFF6B6B);
}

const numbers = TextStyle(fontFeatures: [FontFeature.tabularFigures()]);

ThemeData buildTheme() {
  const scheme = ColorScheme.dark(
    primary: Tone.accent,
    onPrimary: Color(0xFF2A0F06),
    secondary: Tone.accent,
    onSecondary: Color(0xFF2A0F06),
    secondaryContainer: Color(0xFF4A2D23),
    onSecondaryContainer: Tone.text,
    surface: Tone.page,
    onSurface: Tone.text,
    onSurfaceVariant: Tone.quiet,
    surfaceContainerLow: Tone.panel,
    surfaceContainer: Tone.panel,
    surfaceContainerHigh: Tone.raised,
    surfaceContainerHighest: Tone.raised,
    outline: Tone.line,
    outlineVariant: Tone.line,
    error: Tone.error,
  );
  return ThemeData(
    colorScheme: scheme,
    scaffoldBackgroundColor: Tone.page,
    splashFactory: NoSplash.splashFactory,
    visualDensity: VisualDensity.standard,
    dividerTheme: const DividerThemeData(color: Tone.line, thickness: 1, space: 1),
    appBarTheme: const AppBarThemeData(
      backgroundColor: Tone.page,
      surfaceTintColor: Colors.transparent,
      scrolledUnderElevation: 0,
      systemOverlayStyle: SystemUiOverlayStyle.light,
    ),
    sliderTheme: const SliderThemeData(
      trackHeight: 3,
      activeTrackColor: Tone.accent,
      inactiveTrackColor: Tone.line,
      thumbColor: Tone.text,
      overlayShape: RoundSliderOverlayShape(overlayRadius: 14),
      thumbShape: RoundSliderThumbShape(enabledThumbRadius: 7),
    ),
    filledButtonTheme: FilledButtonThemeData(style: FilledButton.styleFrom(minimumSize: const Size(64, 44))),
    outlinedButtonTheme: OutlinedButtonThemeData(
      style: OutlinedButton.styleFrom(
        minimumSize: const Size(64, 44),
        foregroundColor: Tone.text,
        side: const BorderSide(color: Tone.line),
      ),
    ),
    snackBarTheme: const SnackBarThemeData(
      behavior: SnackBarBehavior.floating,
      backgroundColor: Tone.raised,
      contentTextStyle: TextStyle(color: Tone.text),
    ),
    tooltipTheme: const TooltipThemeData(waitDuration: Duration(milliseconds: 500)),
  );
}
