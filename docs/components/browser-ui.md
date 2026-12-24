# Browser building blocks (`web-shared/ui`)

About a thousand lines of TypeScript that draw both web apps. They replace a framework (decision 156). The apps import them as `eggmail-ui`; Vite and TypeScript turn JSX into calls of `jsx-runtime.ts`, so the apps look like any other JSX program.

## How it works

A part of a page is a function that runs **once** and returns real elements. What can change is passed as a function, and only the place that shows it is updated when it changes. Nothing is drawn a second time to find out what is different.

```tsx
function Counter() {
  const count = state(0);
  const isMany = derived(() => count() > 9);
  return (
    <button class={classes('button', () => isMany() && 'is-many')} onClick={() => count.update((n) => n + 1)}>
      Pressed {count} times
    </button>
  );
}
```

| Building block | What it is for |
|---|---|
| `state(value)` | a value that changes: `x()` reads, `x.set(…)` and `x.update(…)` write |
| `derived(() => …)` | a value worked out from others, again only when one of them changed |
| `effect(() => …)` | something to do whenever a value it reads changes |
| `untracked`, `batch` | read without depending on it; several changes, one update |
| `onShown`, `onEnd` | after the part is on the page; when it leaves it |
| `Show`, `Each` | a part that is there or not; one part per item, moved and kept by its key |
| `WindowedEach` | a long list of which only the rows near the visible ones exist |
| `loaded`, `action`, `every`, `listenTo` | a request that is asked again when what it reads changes; a request a person starts; a timer; an event of the window |
| `lazy`, `provideLocation`, `useLocation`, `focusWhenShown` | code loaded when it is needed, and addresses |
| `createContext`, `Guard`, `createRef`, `uniqueId` | values for everything below; a part that fails without the rest; an element; an id |

## Rules

- **Read what changes inside a function.** `{() => count() + 1}` follows the count, `{count() + 1}` shows it once.
- **A part drawn more than once is a function:** elements exist once and cannot be in two places.
- **What a part starts ends with it.** Timers, listeners and requests made with the building blocks stop by themselves; everything else gets an `onEnd`.
- **Values from the server keep their identity.** `loaded` compares an answer with the one before and keeps the objects that are equal, so a refresh changes only what is different.
- `testing.ts` has `show` and `clearPage` for tests. The tests are in `webmail/tests/ui`.
