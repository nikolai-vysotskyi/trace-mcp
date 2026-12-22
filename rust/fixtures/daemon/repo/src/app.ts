export class Greeter {
  greet(name: string): string {
    return formatGreeting(name);
  }
}

export function formatGreeting(name: string): string {
  return `Hello, ${name}`;
}

export function run(): string {
  const greeter = new Greeter();
  return greeter.greet('world');
}
