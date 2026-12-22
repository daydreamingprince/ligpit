import { cleanup, render } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { DropOverlay } from './DropOverlay';

afterEach(cleanup);

describe('DropOverlay', () => {
  it('is there only while files are over the window', () => {
    const { container, rerender } = render(<DropOverlay visible={false} />);
    expect(container).toBeEmptyDOMElement();
    rerender(<DropOverlay visible />);
    expect(container).toHaveTextContent('Drop to add to your desk');
    expect(container).toHaveTextContent('Your originals stay where they are.');
  });
});
