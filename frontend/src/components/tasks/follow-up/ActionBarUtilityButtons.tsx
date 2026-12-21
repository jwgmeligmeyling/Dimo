import { Archive, Lightbulb, Loader2 } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { Button } from '@/components/ui/button';

type ActionBarUtilityButtonsProps = {
  compactContextEnabled: boolean;
  canCompactContext: boolean;
  isCompactingContext: boolean;
  promptEnhancementEnabled: boolean;
  isEnhancingPrompt: boolean;
  canEnhancePrompt: boolean;
  onCompactContext: () => void;
  onEnhancePrompt: () => void;
};

export function ActionBarUtilityButtons({
  compactContextEnabled,
  canCompactContext,
  isCompactingContext,
  promptEnhancementEnabled,
  isEnhancingPrompt,
  canEnhancePrompt,
  onCompactContext,
  onEnhancePrompt,
}: ActionBarUtilityButtonsProps) {
  const { t } = useTranslation('tasks');
  const compactContextLabel = t('composer.compactContext');
  const enhancePromptLabel = isEnhancingPrompt
    ? t('composer.stopEnhancePrompt')
    : t('composer.enhancePrompt');

  return (
    <>
      {compactContextEnabled ? (
        <Button
          onClick={onCompactContext}
          disabled={!canCompactContext || isCompactingContext}
          size="sm"
          variant="ghost"
          className="h-7 w-7 p-0"
          title={compactContextLabel}
          aria-label={compactContextLabel}
        >
          {isCompactingContext ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Archive className="h-3.5 w-3.5" />
          )}
        </Button>
      ) : null}

      {promptEnhancementEnabled ? (
        <Button
          onClick={onEnhancePrompt}
          disabled={!canEnhancePrompt && !isEnhancingPrompt}
          size="sm"
          variant="ghost"
          className="h-7 w-7 p-0"
          title={enhancePromptLabel}
          aria-label={enhancePromptLabel}
          aria-busy={isEnhancingPrompt}
        >
          {isEnhancingPrompt ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <Lightbulb className="h-3.5 w-3.5" />
          )}
        </Button>
      ) : null}
    </>
  );
}
