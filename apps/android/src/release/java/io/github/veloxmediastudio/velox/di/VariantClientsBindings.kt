package io.github.veloxmediastudio.velox.di

import dev.zacsweers.metro.AppScope
import dev.zacsweers.metro.ContributesTo
import dev.zacsweers.metro.Provides
import dev.zacsweers.metro.SingleIn
import io.github.veloxmediastudio.velox.core.EmptyNearbyDiscoveryClient
import io.github.veloxmediastudio.velox.data.LibraryClients
import io.github.veloxmediastudio.velox.data.model.EmptyImageCacheClient
import io.github.veloxmediastudio.velox.data.model.EmptyLibraryBrowseClient
import io.github.veloxmediastudio.velox.data.model.EmptySearchClient
import io.github.veloxmediastudio.velox.data.model.EmptySourceSetupClient
import io.github.veloxmediastudio.velox.data.model.EmptySourcesClient

@ContributesTo(AppScope::class)
interface ReleaseClientsBindings {
    @Provides
    @SingleIn(AppScope::class)
    fun provideFallbackClientsFactory(): FallbackClientsFactory = object : FallbackClientsFactory {
        override fun create(scenario: String?): VeloxClients = VeloxClients(
            libraryClient = LibraryClients.create(null),
            browseClient = EmptyLibraryBrowseClient,
            sourcesClient = EmptySourcesClient,
            setupClient = EmptySourceSetupClient,
            searchClient = EmptySearchClient,
            nearbyClient = EmptyNearbyDiscoveryClient,
            imageCacheClient = EmptyImageCacheClient,
        )
    }
}
