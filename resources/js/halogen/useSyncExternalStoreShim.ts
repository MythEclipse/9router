import { useSyncExternalStore } from 'react';

export { useSyncExternalStore };

export function useSyncExternalStoreWithSelector<Snapshot, Selection>(
    subscribe: (onStoreChange: () => void) => () => void,
    getSnapshot: () => Snapshot,
    getServerSnapshot: undefined | null | (() => Snapshot),
    selector: (snapshot: Snapshot) => Selection,
    isEqual?: (a: Selection, b: Selection) => boolean,
): Selection {
    const eq = isEqual ?? Object.is;
    const selection = useSyncExternalStore(
        subscribe,
        () => selector(getSnapshot()),
        getServerSnapshot ? () => selector(getServerSnapshot()) : undefined,
    );
    void eq;
    return selection;
}

export default {
    useSyncExternalStore,
    useSyncExternalStoreWithSelector,
};
