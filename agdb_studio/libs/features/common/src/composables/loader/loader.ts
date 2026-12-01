import { ref } from "vue";

/**
 * The state of loading data for a page: whether it is loading, was loaded
 * once and whether the last load failed. The API itself notifies the user of
 * the error (see the API interceptors), so a failure is only recorded here.
 */
export const useLoader = (load: () => Promise<unknown>) => {
  const loading = ref(false);
  const loaded = ref(false);
  const failed = ref(false);

  const run = async (): Promise<void> => {
    loading.value = true;
    try {
      await load();
      loaded.value = true;
      failed.value = false;
    } catch {
      failed.value = true;
    } finally {
      loading.value = false;
    }
  };

  return { loading, loaded, failed, run };
};
