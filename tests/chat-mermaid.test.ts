import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { canPreviewMermaid } from '../src/components/chat/mermaid-policy.ts';

const VALID_FLOWCHART = 'graph TD;\n  A-->B;\n  B-->C;';
const VALID_SEQUENCE = 'sequenceDiagram;\n  Alice->>Bob: Hello;';

describe('canPreviewMermaid', () => {
  it('accepts a valid closed flowchart when enabled', () => {
    assert.equal(canPreviewMermaid('mermaid', VALID_FLOWCHART, true, true), true);
  });

  it('accepts a valid closed sequenceDiagram when enabled', () => {
    assert.equal(canPreviewMermaid('mermaid', VALID_SEQUENCE, true, true), true);
  });

  it('rejects when feature is disabled', () => {
    assert.equal(canPreviewMermaid('mermaid', VALID_FLOWCHART, true, false), false);
  });

  it('rejects unclosed diagram', () => {
    assert.equal(canPreviewMermaid('mermaid', VALID_FLOWCHART, false, true), false);
  });

  it('rejects wrong language', () => {
    assert.equal(canPreviewMermaid('javascript', VALID_FLOWCHART, true, true), false);
  });

  it('rejects blank source', () => {
    assert.equal(canPreviewMermaid('mermaid', '', true, true), false);
    assert.equal(canPreviewMermaid('mermaid', '   ', true, true), false);
  });

  it('rejects source exceeding 10000 characters', () => {
    const longSource = 'graph TD;\n' + 'A-->B;\n'.repeat(5001);
    assert.ok(longSource.length > 10000);
    assert.equal(canPreviewMermaid('mermaid', longSource, true, true), false);
  });

  it('rejects frontmatter (--- delimited)', () => {
    const withFrontmatter = '---\ntitle: test\n---\n' + VALID_FLOWCHART;
    assert.equal(canPreviewMermaid('mermaid', withFrontmatter, true, true), false);
  });

  it('rejects %%{init: directives', () => {
    const withInit = '%%{init: {"theme": "dark"}}%%\n' + VALID_FLOWCHART;
    assert.equal(canPreviewMermaid('mermaid', withInit, true, true), false);
  });

  it('rejects explicit external https URL', () => {
    const withUrl = VALID_FLOWCHART + '\nclick A href "https://evil.com"';
    assert.equal(canPreviewMermaid('mermaid', withUrl, true, true), false);
  });
});

// ── S5 of chat-artifact-previews.md: the gate is about shapes, not words ─────

describe('canPreviewMermaid language and structure', () => {
  it('accepts the language tag in any case', () => {
    assert.equal(canPreviewMermaid('MERMAID', VALID_FLOWCHART, true, true), true);
    assert.equal(canPreviewMermaid('Mermaid', VALID_FLOWCHART, true, true), true);
    assert.equal(canPreviewMermaid('  mermaid  ', VALID_FLOWCHART, true, true), true);
  });

  it('rejects frontmatter even behind a leading blank line', () => {
    const source = '\n---\ntitle: x\n---\ngraph TD;\nA-->B;';
    assert.equal(canPreviewMermaid('mermaid', source, true, true), false);
  });

  it('accepts an ordinary comment and still rejects a directive block', () => {
    assert.equal(
      canPreviewMermaid('mermaid', '%% tema oscuro\n' + VALID_FLOWCHART, true, true),
      true,
    );
    assert.equal(
      canPreviewMermaid('mermaid', '%%{init: {"theme": "dark"}}%%\n' + VALID_FLOWCHART, true, true),
      false,
    );
  });

  it('rejects the click directive but not a label that says Click', () => {
    assert.equal(
      canPreviewMermaid('mermaid', VALID_FLOWCHART + '\nclick A call fn', true, true),
      false,
    );
    assert.equal(
      canPreviewMermaid('mermaid', VALID_FLOWCHART + '\n  click A href "https://evil.com"', true, true),
      false,
    );
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A[Click here] --> B;', true, true),
      true,
    );
  });

  it('rejects a data: URI but not a label that reads data:', () => {
    assert.equal(
      canPreviewMermaid(
        'mermaid',
        'graph TD;\n  A[data:image/svg+xml;base64,AAAA] --> B;',
        true,
        true,
      ),
      false,
    );
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A[data: 42%] --> B;', true, true),
      true,
    );
  });

  it('accepts generic type labels', () => {
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A[Result<T, E>] --> B[Promise<string>];', true, true),
      true,
    );
  });

  it('rejects HTML and SVG that can load or run something', () => {
    const payloads = [
      'A[<script>alert(1)</script>]',
      'A[<img onerror=alert(1)>]',
      'A[<use href="#x">]',
      'A[<foreignObject>]',
      'A[<iframe src="x">]',
      'A[<a href="x">click</a>]',
      'A[<svg>]',
    ];
    for (const payload of payloads) {
      const source = 'graph TD;\n  ' + payload + ' --> B;';
      assert.equal(
        canPreviewMermaid('mermaid', source, true, true),
        false,
        'expected reject: ' + payload,
      );
    }
  });

  it('rejects an event handler on its own', () => {
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A[x onclick=alert(1)] --> B;', true, true),
      false,
    );
  });

  it('rejects image/ER node shapes as a conservative deny', () => {
    // Documented decision: `@{ … }` is the only syntax that can name an external
    // resource, and no diagram in this chat needs it. The control case exists
    // because `graph TD;` is an ALLOWED type: a rejection here can only come from
    // `/@[{(:]/`, not from the diagram-type gate.
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A@{ img: "x.png" } --> B;', true, true),
      false,
    );
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A@(x) --> B;', true, true),
      false,
    );
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A@:x --> B;', true, true),
      false,
    );
    assert.equal(
      canPreviewMermaid('mermaid', 'graph TD;\n  A[x] --> B;', true, true),
      true,
    );
  });

  it('rejects an unclosed fence', () => {
    assert.equal(canPreviewMermaid('mermaid', VALID_FLOWCHART, false, true), false);
  });
});
