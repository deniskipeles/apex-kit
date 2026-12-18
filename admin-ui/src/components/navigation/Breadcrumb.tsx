import React from 'react';
import { ChevronRight, Home } from 'lucide-react';
import { ViewState } from '../../types';

export interface BreadcrumbItem {
  label: string;
  view: string;
}

interface BreadcrumbProps {
  items: BreadcrumbItem[];
  onNavigate: (view: ViewState) => void;
}

export const Breadcrumb = ({ items, onNavigate }: BreadcrumbProps) => {
  // Scoped views (sandbox__*, tenant__*) are composed at runtime, so they cannot be narrowed.
  const navigate = (view: string) => onNavigate(view as ViewState);

  return (
    <nav className="flex items-center text-sm font-medium text-muted-foreground">
      <button
        onClick={() => navigate(items[0]?.view || 'dashboard')}
        className="flex items-center gap-1.5 hover:text-primary transition-colors"
      >
        <Home className="h-4 w-4" />
      </button>
      {items.slice(1).map((item, index) => (
        <React.Fragment key={index}>
          <ChevronRight className="h-4 w-4 mx-1" />
          <button
            onClick={() => navigate(item.view)}
            className={`capitalize ${index === items.length - 2 ? 'text-foreground font-semibold' : 'hover:text-primary transition-colors'}`}
          >
            {item.label}
          </button>
        </React.Fragment>
      ))}
    </nav>
  );
};
