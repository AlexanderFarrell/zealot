/** Paths of recently closed tabs, newest last, for Reopen Closed Tab (Z288). Session only. */
export class ClosedTabs {
    private readonly paths: string[] = [];

    constructor(private readonly limit = 25) {}

    push(path: string): void {
        this.paths.push(path);
        if (this.paths.length > this.limit) this.paths.shift();
    }

    pop(): string | undefined {
        return this.paths.pop();
    }

    get size(): number {
        return this.paths.length;
    }
}
