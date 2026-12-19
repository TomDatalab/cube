// The name and logo of a connector by its driver (`CUBEJS_DB_TYPE`): the
// wizard's map first, then the connectors it does not list.
import envVarsDbMap from './env-vars-db-map';
import { CONNECTOR_LOGOS } from './connector-logos';

export type ConnectorLook = { title: string; logo?: string };

export function connectorLook(driver: string | null | undefined): ConnectorLook | undefined {
  if (!driver) {
    return undefined;
  }
  for (const group of envVarsDbMap) {
    const db = group.databases.find((d: { driver: string }) => d.driver === driver);
    if (db) {
      return { title: db.title, logo: db.logo };
    }
  }
  return CONNECTOR_LOGOS[driver];
}
