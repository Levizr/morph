// Classes imported by the conformance app. `instanceof` must see these as
// constructors through the module graph, and inheritance must answer for
// the base class too.
export class Animal {
  name = "animal"

  speak(): string {
    return "..."
  }
}

export class Dog extends Animal {
  name = "dog"

  speak(): string {
    return "woof"
  }
}
