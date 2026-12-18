import React from 'react';
import { Hash } from 'lucide-react';
import { TextInput, TextInputProps } from './TextInput';

export const NumberInput = React.forwardRef<HTMLInputElement, TextInputProps>((props, ref) => {
  return <TextInput ref={ref} type="number" icon={<Hash className="h-4 w-4" />} {...props} />;
});
NumberInput.displayName = 'NumberInput';
