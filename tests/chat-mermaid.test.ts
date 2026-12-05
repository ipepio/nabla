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
