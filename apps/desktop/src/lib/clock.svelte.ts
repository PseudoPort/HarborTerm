/** Goes on once a second, for the texts that count time. */
export const clock = $state({ now: Date.now() });

setInterval(() => (clock.now = Date.now()), 1000);