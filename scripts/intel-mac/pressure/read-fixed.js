(() => [globalThis.cycleRef.deref() !== undefined, globalThis.keptRef.deref() === globalThis.kept, globalThis.allocations ?? null, globalThis.lastAllocation.deref() !== undefined])()
