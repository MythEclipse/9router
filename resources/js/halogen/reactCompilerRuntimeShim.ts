import * as React from 'react';

const $empty = Symbol.for('react.memo_cache_sentinel');

export function c(size: number): Array<unknown> {
    const runtime = (React as unknown as { __COMPILER_RUNTIME?: { c?: (n: number) => Array<unknown> } })
        .__COMPILER_RUNTIME;
    if (typeof runtime?.c === 'function') {
        return runtime.c(size);
    }
    return React.useMemo(() => {
        const cache = new Array(size);
        for (let i = 0; i < size; i++) {
            cache[i] = $empty;
        }
        (cache as unknown as Record<symbol, boolean>)[$empty] = true;
        return cache;
    }, []);
}
