import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import App from './App';

describe('App', () => {
  it('renders the app name', () => {
    render(<App />);
    expect(screen.getByRole('heading', { name: 'Ligpit' })).toBeInTheDocument();
  });

  it('shows the starting placeholder', () => {
    render(<App />);
    expect(screen.getByText('Ligpit is starting')).toBeInTheDocument();
  });
});
