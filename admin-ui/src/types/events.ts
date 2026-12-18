import type { ChangeEvent } from 'react';

// One type for every onChange handler: inputs, textareas and selects all
// assign to it, and handlers only ever read e.target.value.
export type InputChangeEvent = ChangeEvent<
  HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement
>;
