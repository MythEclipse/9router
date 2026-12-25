import { json } from '@codemirror/lang-json';
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { EditorState, type Extension } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { tags } from '@lezer/highlight';
import { basicSetup } from 'codemirror';
import { useEffect, useRef } from 'react';

interface CodeEditorProps {
    value: string;
    onChange?: (value: string) => void;
    language?: 'json' | 'plaintext';
    height?: string;
    readOnly?: boolean;
}

const routerHighlightStyle = HighlightStyle.define([
    { tag: tags.propertyName, color: '#93c5fd' },
    { tag: tags.string, color: '#86efac' },
    { tag: tags.number, color: '#fdba74' },
    { tag: tags.bool, color: '#f9a8d4' },
    { tag: tags.null, color: '#f87171' },
    { tag: tags.punctuation, color: '#a3a3a3' },
]);

function createTheme(height: string): Extension {
    return EditorView.theme(
        {
            '&': {
                backgroundColor: '#1a1a1a',
                color: '#ededed',
                fontSize: '12px',
                fontFamily:
                    'ui-monospace, SFMono-Regular, Menlo, Monaco, Consolas, "Liberation Mono", "Courier New", monospace',
                height,
            },
            '.cm-scroller': {
                overflow: 'auto',
                fontFamily: 'inherit',
            },
            '.cm-content': {
                caretColor: '#e56a4a',
                padding: '8px 0',
            },
            '.cm-cursor, .cm-dropCursor': {
                borderLeftColor: '#e56a4a',
            },
            '.cm-gutters': {
                backgroundColor: '#1f1f1e',
                color: '#6b7280',
                borderRight: '1px solid #2a2a2a',
            },
            '.cm-activeLine': {
                backgroundColor: 'rgba(229, 106, 74, 0.08)',
            },
            '.cm-activeLineGutter': {
                backgroundColor: 'rgba(229, 106, 74, 0.12)',
                color: '#ededed',
            },
            '&.cm-focused .cm-selectionBackground, ::selection': {
                backgroundColor: 'rgba(229, 106, 74, 0.25)',
            },
        },
        { dark: true },
    );
}

function getCspNonce(): string | undefined {
    if (typeof document === 'undefined') return undefined;
    const meta = document.querySelector('meta[name="csp-nonce"], meta[property="csp-nonce"]');
    const metaContent = meta?.getAttribute('content');
    if (metaContent) return metaContent;
    const nonceEl = document.querySelector('style[nonce], script[nonce]');
    return nonceEl?.getAttribute('nonce') || (nonceEl as HTMLElement | null)?.nonce || undefined;
}

export default function CodeEditor({
    value,
    onChange,
    language = 'plaintext',
    height = '400px',
    readOnly = false,
}: CodeEditorProps) {
    const containerRef = useRef<HTMLDivElement | null>(null);
    const viewRef = useRef<EditorView | null>(null);
    const onChangeRef = useRef(onChange);

    useEffect(() => {
        onChangeRef.current = onChange;
    }, [onChange]);

    useEffect(() => {
        const parent = containerRef.current;
        if (!parent) return;

        const cspNonce = getCspNonce();
        const extensions: Extension[] = [
            ...(cspNonce ? [EditorView.cspNonce.of(cspNonce)] : []),
            basicSetup,
            EditorView.lineWrapping,
            createTheme(height),
            syntaxHighlighting(routerHighlightStyle),
            EditorView.updateListener.of((update) => {
                if (update.docChanged) {
                    onChangeRef.current?.(update.state.doc.toString());
                }
            }),
        ];

        if (language === 'json') {
            extensions.push(json());
        }
        if (readOnly) {
            extensions.push(EditorState.readOnly.of(true));
        }

        const view = new EditorView({
            state: EditorState.create({
                doc: value,
                extensions,
            }),
            parent,
        });
        viewRef.current = view;

        return () => {
            view.destroy();
            viewRef.current = null;
        };
        // Only recreate editor when structural props change.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [language, height, readOnly]);

    useEffect(() => {
        const view = viewRef.current;
        if (!view) return;
        const current = view.state.doc.toString();
        if (value !== current) {
            view.dispatch({
                changes: { from: 0, to: current.length, insert: value },
            });
        }
    }, [value]);

    return <div ref={containerRef} className="w-full overflow-hidden" />;
}
