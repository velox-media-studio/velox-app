package io.github.veloxmediastudio.velox.di

import dev.zacsweers.metro.AppScope
import dev.zacsweers.metro.ContributesTo
import dev.zacsweers.metro.Provides
import dev.zacsweers.metro.SingleIn
import io.github.veloxmediastudio.velox.sample.SampleImageCacheClient
import io.github.veloxmediastudio.velox.sample.SampleLibraryBrowseClient
import io.github.veloxmediastudio.velox.sample.SampleLibraryClient
import io.github.veloxmediastudio.velox.sample.SampleNearbyDiscoveryClient
import io.github.veloxmediastudio.velox.sample.SamplePreviewCacheClient
import io.github.veloxmediastudio.velox.sample.SampleStorageClient
import io.github.veloxmediastudio.velox.sample.SampleSearchClient
import io.github.veloxmediastudio.velox.sample.SampleSetupClient
import io.github.veloxmediastudio.velox.sample.SampleSourcesClient

@ContributesTo(AppScope::class)
interface DebugClientsBindings {
    @Provides
    @SingleIn(AppScope::class)
    fun provideFallbackClientsFactory(): FallbackClientsFactory = object : FallbackClientsFactory {
        override fun create(scenario: String?): VeloxClients {
            val sources = SampleSourcesClient(scenario)
            return VeloxClients(
                libraryClient = SampleLibraryClient(scenario),
                browseClient = SampleLibraryBrowseClient(scenario),
                sourcesClient = sources,
                setupClient = SampleSetupClient(sources),
                searchClient = SampleSearchClient(),
                nearbyClient = SampleNearbyDiscoveryClient(),
                imageCacheClient = SampleImageCacheClient(),
                previewCacheClient = SamplePreviewCacheClient(),
                storageClient = SampleStorageClient(),
            )
        }
    }
}
