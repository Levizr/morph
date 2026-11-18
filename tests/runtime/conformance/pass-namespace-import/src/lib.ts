export const token = "lib-token"

export function greet(name: string): string {
  return "hi " + name
}

export function sum(...nums: number[]): number {
  let total = 0
  for (const n of nums) {
    total += n
  }
  return total
}

export class Animal {
  kind = "animal"

  speak(): string {
    return "..."
  }
}

export class Dog extends Animal {
  name: string
  static count = 0
  static total = 0

  constructor(name: string) {
    super()
    this.name = name
    Dog.count += 1
  }

  speak(): string {
    return "woof " + this.name
  }

  static bump(): number {
    Dog.total += 1
    return Dog.total
  }

  static get label(): string {
    return "dogs"
  }
}

export enum Kind {
  Red = 1,
  Blue = 2,
  Green = Red + Blue,
}

export default function shout(text: string): string {
  return text + "!"
}
