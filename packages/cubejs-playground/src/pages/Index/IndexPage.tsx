import { useEffect, useLayoutEffect, useState } from 'react';
import { useHistory } from 'react-router-dom';

import { useIsMounted, usePlaygroundContext, useRbac } from '../../hooks';
import { playgroundFetch } from '../../shared/helpers';
import { PLAYGROUND_PATH } from '../../shared/paths';

export function IndexPage() {
  const { push } = useHistory();
  const isMounted = useIsMounted();
  const context = usePlaygroundContext();
  // `playground/files` is for platform admins: anyone else starts in the
  // query builder.
  const { isAdmin } = useRbac();

  const [files, setFiles] = useState<any[] | null>(null);

  useEffect(() => {
    if (!isAdmin) {
      push(PLAYGROUND_PATH);
      return;
    }

    async function loadFiles() {
      const res = await playgroundFetch('playground/files');
      const result = await res.json();

      if (result.error?.includes('Model files not found')) {
        setFiles([]);
      } else if (result.error) {
        throw result.error;
      }

      if (isMounted()) {
        setFiles(result.files);
      }
    }

    loadFiles();
  }, [isAdmin]);

  useLayoutEffect(() => {
    if (context && files != null) {
      if (context.shouldStartConnectionWizardFlow) {
        push('/connection');
      } else if (
        !files.length
        || (files.length === 1 && files[0].fileName === 'Orders.js')
      ) {
        push('/schema');
      } else {
        push(PLAYGROUND_PATH);
      }
    }
  }, [context, files]);

  return null;
}
