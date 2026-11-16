// Cross-file numeric and string enums. Enum declarations emit no C++
// runtime object: every member access inlines to its number/string value.
export enum Shade {
  Light = 10,
  Mid = Light + 10,
  Dark = Mid << 1,
}

export enum Tone {
  Warm = "warm",
  Cool = "cool",
  Base = Warm,
}

export function darkShade(): Shade {
  return Shade.Dark
}
