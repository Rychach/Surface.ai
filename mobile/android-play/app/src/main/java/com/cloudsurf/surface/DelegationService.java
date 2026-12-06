package com.cloudsurf.surface;

import com.google.androidbrowserhelper.locationdelegation.LocationDelegationExtraCommandHandler;

/**
 * Lets the Surface site use this app's own location permission. Without it
 * the browser behind the app asks on the site's behalf; with it, Android asks
 * the rider "Allow Surface to access this device's location?" and the choice
 * sits under Surface in the phone's settings, where a rider expects it.
 */
public class DelegationService extends com.google.androidbrowserhelper.trusted.DelegationService {
    @Override
    public void onCreate() {
        super.onCreate();
        registerExtraCommandHandler(new LocationDelegationExtraCommandHandler());
    }
}
