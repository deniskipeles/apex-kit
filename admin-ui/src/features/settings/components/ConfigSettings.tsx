import React, { useState, useEffect, useCallback } from 'react';
import { Settings2, Plus, Trash2, Edit2, Lock, RefreshCw, FileJson, Type } from 'lucide-react';
import {
  Card,
  CardHeader,
  CardTitle,
  CardContent,
  Button,
  Input,
  Label,
  Switch,
  Badge,
} from '../../../components/ui/Elements';
import { Dialog } from '../../../components/ui/Dialog';
import { JSONEditor } from '../../../components/form/JsonEditor'; // Import JSON Editor
import { configService, ConfigItem } from '@/src/features/settings/services/configService';
import { useToast } from '../../../components/feedback/Toast';
import type { InputChangeEvent } from '../../../types/events';

export const ConfigSettings = () => {
  // state ...
  const [configs, setConfigs] = useState<ConfigItem[]>([]);
  const [isModalOpen, setIsModalOpen] = useState(false);
  const [editingItem, setEditingItem] = useState<ConfigItem | null>(null);

  // Form State
  const [formKey, setFormKey] = useState('');
  const [formValue, setFormValue] = useState('');
  const [formEncrypt, setFormEncrypt] = useState(false);
  const [isJsonMode, setIsJsonMode] = useState(false); // [NEW] Toggle mode
  const [isSaving, setIsSaving] = useState(false);

  const { toast } = useToast();

  // ... loadConfigs, handleDelete ...
  const loadConfigs = useCallback(async () => {
    try {
      const data = await configService.list();
      setConfigs(data);
    } catch {
      toast('Failed to load system configs', 'error');
    }
  }, [toast]);

  useEffect(() => {
    loadConfigs();
  }, [loadConfigs]);

  const handleDelete = async (key: string) => {
    if (!confirm(`Are you sure you want to delete '${key}'? This may break system functionality.`))
      return;
    try {
      await configService.delete(key);
      toast('Configuration deleted', 'success');
      loadConfigs();
    } catch {
      toast('Failed to delete', 'error');
    }
  };

  const handleOpenModal = (item?: ConfigItem) => {
    if (item) {
      setEditingItem(item);
      setFormKey(item.key);
      setFormEncrypt(item.encrypted);

      // Detect if value is JSON
      let isJson = false;
      let val = item.value || '';

      if (!item.encrypted) {
        try {
          const parsed = JSON.parse(val);
          if (typeof parsed === 'object' && parsed !== null) {
            isJson = true;
            // Prettify
            val = JSON.stringify(parsed, null, 2);
          }
        } catch {
          // Not JSON: keep the raw text.
        }
      }

      setIsJsonMode(isJson);
      setFormValue(val);
    } else {
      setEditingItem(null);
      setFormKey('');
      setFormValue('');
      setFormEncrypt(false);
      setIsJsonMode(false);
    }
    setIsModalOpen(true);
  };

  const handleSave = async () => {
    if (!formKey) return;
    setIsSaving(true);
    try {
      // If JSON mode, ensure valid JSON
      let valToSend = formValue;
      if (isJsonMode) {
        try {
          // Minify for storage (optional, but good practice)
          valToSend = JSON.stringify(JSON.parse(formValue));
        } catch {
          toast('Invalid JSON format', 'error');
          setIsSaving(false);
          return;
        }
      }

      await configService.set(formKey, valToSend, formEncrypt);
      toast(`Configuration '${formKey}' saved`, 'success');
      setIsModalOpen(false);
      loadConfigs();
    } catch {
      toast('Failed to save configuration', 'error');
    } finally {
      setIsSaving(false);
    }
  };

  return (
    <div className="space-y-6">
      <Card>
        {/* ... Header ... */}
        <CardHeader className="flex flex-row items-center justify-between">
          <CardTitle className="flex items-center gap-2">
            <Settings2 className="h-4 w-4" /> System Config Registry
          </CardTitle>
          <div className="flex gap-2">
            <Button variant="ghost" size="icon" onClick={loadConfigs}>
              <RefreshCw className="h-4 w-4" />
            </Button>
            <Button size="sm" onClick={() => handleOpenModal()}>
              <Plus className="mr-2 h-4 w-4" /> Add Key
            </Button>
          </div>
        </CardHeader>

        <CardContent>
          {configs.length === 0 ? (
            <div className="rounded-md border border-border bg-card p-8 text-center text-muted-foreground text-sm">
              No custom configurations found.
            </div>
          ) : (
            <div className="space-y-4">
              {/* 1. Mobile & Tablet Card View (Visible below 768px) */}
              <div className="grid grid-cols-1 gap-4 md:hidden">
                {configs.map((item) => (
                  <div
                    key={item.key}
                    className="bg-card border border-border rounded-xl p-4 space-y-3 relative group"
                  >
                    <div className="flex items-start justify-between gap-4">
                      <div className="min-w-0 flex-1">
                        <div
                          className="font-mono font-bold text-sm text-primary truncate"
                          title={item.key}
                        >
                          {item.key}
                        </div>
                        <div className="text-[10px] text-muted-foreground mt-1">
                          Updated {new Date(item.updated_at).toLocaleDateString()}
                        </div>
                      </div>

                      <div className="shrink-0">
                        {item.encrypted ? (
                          <Badge
                            variant="outline"
                            className="text-[9px] gap-1 border-emerald-500/20 text-emerald-500 bg-emerald-500/10 py-0.5 px-2"
                          >
                            <Lock className="h-3 w-3" /> Encrypted
                          </Badge>
                        ) : (
                          <Badge variant="secondary" className="text-[9px] py-0.5 px-2">
                            Plain
                          </Badge>
                        )}
                      </div>
                    </div>

                    {/* Value Area */}
                    <div className="font-mono text-xs text-muted-foreground bg-secondary/10 p-2.5 rounded border border-border/50 break-all truncate">
                      {item.encrypted
                        ? '••••••'
                        : item.value || (
                            <span className="text-muted-foreground/30 italic">No value</span>
                          )}
                    </div>

                    {/* Action Row */}
                    <div className="flex justify-end gap-2 pt-3 border-t border-border/40">
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-8 text-xs px-3"
                        onClick={() => handleOpenModal(item)}
                      >
                        <Edit2 className="h-3.5 w-3.5 mr-1.5" /> Edit
                      </Button>
                      <Button
                        variant="outline"
                        size="sm"
                        className="h-8 text-xs px-3 text-destructive hover:bg-destructive/10"
                        onClick={() => handleDelete(item.key)}
                      >
                        <Trash2 className="h-3.5 w-3.5 mr-1.5" /> Delete
                      </Button>
                    </div>
                  </div>
                ))}
              </div>

              {/* 2. Desktop Table View (Visible at 768px and above) */}
              <div className="hidden md:block rounded-md border border-border bg-card overflow-hidden">
                <table className="w-full text-sm text-left">
                  <thead className="bg-secondary/30 text-xs uppercase font-semibold text-muted-foreground">
                    <tr>
                      <th className="px-4 py-3">Key</th>
                      <th className="px-4 py-3">Value</th>
                      <th className="px-4 py-3 w-[100px]">Status</th>
                      <th className="px-4 py-3 w-[120px] text-right">Updated</th>
                      <th className="px-4 py-3 w-[100px]"></th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border">
                    {configs.map((item) => (
                      <tr key={item.key} className="hover:bg-secondary/10 transition-colors group">
                        <td className="px-4 py-3 font-mono font-medium text-primary max-w-[220px] truncate">
                          {item.key}
                        </td>
                        <td className="px-4 py-3 font-mono text-muted-foreground truncate max-w-[200px]">
                          {item.encrypted ? '******' : item.value}
                        </td>
                        <td className="px-4 py-3">
                          {item.encrypted ? (
                            <Badge
                              variant="outline"
                              className="text-[10px] gap-1 border-emerald-500/20 text-emerald-500 bg-emerald-500/10"
                            >
                              <Lock className="h-3 w-3" /> Encrypted
                            </Badge>
                          ) : (
                            <Badge variant="secondary" className="text-[10px]">
                              Plain
                            </Badge>
                          )}
                        </td>
                        <td className="px-4 py-3 text-right text-xs text-muted-foreground">
                          {new Date(item.updated_at).toLocaleDateString()}
                        </td>
                        <td className="px-4 py-3 text-right">
                          <div className="flex justify-end gap-1 opacity-0 group-hover:opacity-100 transition-opacity">
                            <Button
                              variant="ghost"
                              size="icon"
                              className="h-8 w-8"
                              onClick={() => handleOpenModal(item)}
                            >
                              <Edit2 className="h-4 w-4" />
                            </Button>
                            <Button
                              variant="ghost"
                              size="icon"
                              className="h-8 w-8 text-destructive hover:bg-destructive/10"
                              onClick={() => handleDelete(item.key)}
                            >
                              <Trash2 className="h-4 w-4" />
                            </Button>
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
          )}
        </CardContent>
      </Card>

      <Dialog
        isOpen={isModalOpen}
        onClose={() => setIsModalOpen(false)}
        title={editingItem ? 'Edit Configuration' : 'Add Configuration'}
        size="md"
      >
        <div className="space-y-4">
          <div className="space-y-2">
            <Label required>Config Key</Label>
            <Input
              value={formKey}
              onChange={(e: InputChangeEvent) => setFormKey(e.target.value)}
              placeholder="e.g. STRIPE_SECRET_KEY"
              disabled={!!editingItem}
              className="font-mono"
            />
          </div>

          <div className="space-y-2">
            <div className="flex justify-between items-center">
              <Label required>Value</Label>
              <div className="flex items-center gap-1 bg-secondary/30 p-0.5 rounded-lg border border-border">
                <button
                  onClick={() => setIsJsonMode(false)}
                  className={`px-2 py-0.5 rounded text-[10px] flex items-center gap-1 transition-all ${!isJsonMode ? 'bg-background shadow-sm text-foreground' : 'text-muted-foreground hover:text-foreground'}`}
                >
                  <Type className="h-3 w-3" /> Text
                </button>
                <button
                  onClick={() => setIsJsonMode(true)}
                  className={`px-2 py-0.5 rounded text-[10px] flex items-center gap-1 transition-all ${isJsonMode ? 'bg-background shadow-sm text-foreground' : 'text-muted-foreground hover:text-foreground'}`}
                >
                  <FileJson className="h-3 w-3" /> JSON
                </button>
              </div>
            </div>

            {editingItem && editingItem.encrypted ? (
              <p className="text-xs text-muted-foreground mb-2 p-2 bg-secondary/10 rounded border border-border">
                Value is encrypted. Entering a new value will overwrite it.
              </p>
            ) : null}

            {/* Input Switcher */}
            {isJsonMode ? (
              <div className="h-[200px] border border-input rounded-md overflow-hidden">
                <JSONEditor value={formValue} onChange={setFormValue} height="100%" />
              </div>
            ) : (
              <div className="relative">
                <Input
                  type={formEncrypt ? 'password' : 'text'}
                  value={formValue}
                  onChange={(e: InputChangeEvent) => setFormValue(e.target.value)}
                  placeholder="Enter value..."
                />
              </div>
            )}
          </div>

          <div className="flex items-center justify-between p-3 border border-border rounded bg-secondary/5">
            <div className="space-y-0.5">
              <Label>Encrypt Value</Label>
              <p className="text-[10px] text-muted-foreground">
                Store securely using system master key.
              </p>
            </div>
            <Switch checked={formEncrypt} onCheckedChange={setFormEncrypt} disabled={isJsonMode} />
          </div>

          <div className="flex justify-end gap-2 pt-2">
            <Button variant="ghost" onClick={() => setIsModalOpen(false)}>
              Cancel
            </Button>
            <Button
              onClick={handleSave}
              isLoading={isSaving}
              disabled={!formKey || (!formValue && !editingItem)}
            >
              {editingItem ? 'Update' : 'Create'}
            </Button>
          </div>
        </div>
      </Dialog>
    </div>
  );
};
